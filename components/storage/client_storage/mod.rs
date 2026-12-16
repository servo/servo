/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The client storage thread.
//!
//! The thread owns the client storage registry, which tracks the storage of
//! each origin, and reads two kinds of input:
//!
//! - control messages ([`ClientStorageThreadMessage`]) on its control channel,
//!   from the constellation and from the other storage threads
//! - events from client storage connections, see `crate::connection`: the
//!   requests of clients, such as globals in script, and the end of each
//!   connection.
//!
//! For each connection, the thread keeps a `ClientStorageConnection`, and
//! connections with the same storage key share an `OriginState`. Both are
//! released when their connections end.
//!
//! The parts of the thread are split into files next to this one:
//!
//! - `connection.rs`: what the thread keeps for each connection
//! - `origin.rs`: the state shared by all connections of a storage key
//! - `storage_manager.rs`: StorageManager requests

use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::thread;

use crossbeam_channel::{Receiver, Select};
use log::warn;
use servo_base::generic_channel::{
    self, GenericCallback, GenericReceiver, GenericSender, RoutedReceiver,
};
use servo_base::id::{BrowsingContextId, WebViewId};
use servo_url::ImmutableOrigin;
use storage_traits::client_storage::connection::{
    ClientStorageProtocol, Request, RequestId, Response, ToClient,
};
use storage_traits::client_storage::{
    ClientStorageThreadHandle, ClientStorageThreadMessage, StorageKey, StorageProxyMap, StorageType,
};
use vedro::{ClientStorageError, RegistryEngine, Shed, SqliteEngine};

use self::connection::ClientStorageConnection;
use self::origin::OriginState;
use self::storage_manager::handle_storage_manager_request;
use crate::DataDirectory;
use crate::connection::{Acceptor, ConnectionId, DestroyReason};

mod connection;
mod origin;
mod storage_manager;

pub trait ClientStorageThreadFactory {
    fn new(storage_directory: &DataDirectory) -> Self;
}

impl ClientStorageThreadFactory for ClientStorageThreadHandle {
    fn new(storage_directory: &DataDirectory) -> ClientStorageThreadHandle {
        let (generic_sender, generic_receiver) = generic_channel::channel().unwrap();
        let storage_directory = storage_directory.subdirectory("client-storage-v1");
        std::fs::create_dir_all(&storage_directory)
            .expect("Failed to create ClientStorage storage directory");
        let sender_clone = generic_sender.clone();
        thread::Builder::new()
            .name("ClientStorageThread".to_owned())
            .spawn(move || {
                let engine = SqliteEngine::new(storage_directory.clone()).unwrap_or_else(|error| {
                    warn!("Failed to initialize ClientStorage engine into storage dir: {error:?}");
                    SqliteEngine::memory(storage_directory).unwrap()
                });
                ClientStorageThread::new(sender_clone, generic_receiver, engine).start();
            })
            .expect("Thread spawning failed");

        ClientStorageThreadHandle::new(generic_sender)
    }
}

struct ClientStorageThread<E: RegistryEngine> {
    receiver: RoutedReceiver<ClientStorageThreadMessage>,
    sender: GenericSender<ClientStorageThreadMessage>,
    engine: E,
    acceptor: Acceptor<ClientStorageProtocol>,
    client_storage_connections: HashMap<ConnectionId, ClientStorageConnection>,
    /// The state of each storage key that has at least one connection.
    origins: HashMap<StorageKey, Weak<OriginState>>,
    /// Requests from all connections, and the end of each connection, queued
    /// for this thread.
    events: Receiver<ConnectionEvent>,
}

/// Queued for the client storage thread by its connections, see
/// [`crate::connection`].
type ConnectionEvent = crate::connection::ConnectionEvent<ClientStorageProtocol>;

/// Something the client storage thread received.
enum Event {
    Control(Option<ClientStorageThreadMessage>),
    Connection(ConnectionEvent),
}

/// <https://storage.spec.whatwg.org/#obtain-a-storage-bottle-map>
/// Steps 1-3: select the storage shed for `storage_type`.
fn storage_shed<E>(
    storage_type: StorageType,
    webview: Option<WebViewId>,
) -> Result<Shed, ClientStorageError<E>> {
    // Step 1. Let shed be null.
    match storage_type {
        // Step 2. If type is "local", then set shed to the user agent’s storage shed.
        StorageType::Local => Ok(Shed::Local),
        StorageType::Session => {
            // Step 3: Otherwise:
            // Step 3.1: Assert: type is "session".
            let Some(webview) = webview else {
                debug_assert!(false, "Session storage is only available on Window.");
                return Err(ClientStorageError::SessionStorageRequiresWindow);
            };

            // Step 3.2: Set shed to environment’s global object’s associated Document’s
            // node navigable’s traversable navigable’s storage shed.
            // Note: using the browsing context of the webview as the traversable navigable.
            Ok(Shed::Session(
                Into::<BrowsingContextId>::into(webview).to_string(),
            ))
        },
    }
}

/// The origin used by the registry engine for "obtain a local storage shelf".
fn local_storage_origin(origin: &ImmutableOrigin) -> Result<String, String> {
    StorageKey::new(origin.clone())
        .map(|storage_key| storage_key.serialize())
        .ok_or_else(|| "Storage is unavailable for opaque origins".to_owned())
}

impl<E> ClientStorageThread<E>
where
    E: RegistryEngine,
{
    pub fn new(
        sender: GenericSender<ClientStorageThreadMessage>,
        receiver: GenericReceiver<ClientStorageThreadMessage>,
        engine: E,
    ) -> ClientStorageThread<E> {
        let (event_sender, events) = crossbeam_channel::unbounded();
        ClientStorageThread {
            sender,
            receiver: receiver.route_preserving_errors(),
            engine,
            acceptor: Acceptor::new(event_sender),
            client_storage_connections: HashMap::new(),
            origins: HashMap::new(),
            events,
        }
    }

    /// Waits for a control message or for something from a connection.
    fn next_event(&self) -> Event {
        let mut select = Select::new();
        let control = select.recv(&self.receiver);
        select.recv(&self.events);
        let operation = select.select();
        if operation.index() == control {
            Event::Control(operation.recv(&self.receiver).ok().and_then(Result::ok))
        } else {
            Event::Connection(
                operation
                    .recv(&self.events)
                    .expect("The thread keeps a sender for its own events"),
            )
        }
    }

    pub fn start(&mut self) {
        loop {
            let message = match self.next_event() {
                Event::Control(Some(message)) => message,
                Event::Control(None) => break,
                Event::Connection(ConnectionEvent::Request {
                    connection,
                    id,
                    request,
                }) => {
                    self.handle_request(connection, id, request);
                    continue;
                },
                Event::Connection(ConnectionEvent::Destroyed(id, reason)) => {
                    self.remove_client_storage_connection(id, reason);
                    continue;
                },
            };
            match message {
                ClientStorageThreadMessage::ObtainBottleMap {
                    storage_type,
                    storage_identifier,
                    webview,
                    origin,
                    sender,
                } => {
                    let result = storage_shed(storage_type, webview)
                        .and_then(|shed| {
                            self.engine.obtain_a_storage_bottle_map(
                                shed,
                                storage_identifier,
                                &origin.ascii_serialization(),
                            )
                        })
                        // <https://storage.spec.whatwg.org/#obtain-a-storage-bottle-map>
                        // Step 8. Let proxyMap be a new storage proxy map whose backing map is
                        // bottle’s map.
                        // Step 9. Append proxyMap to bottle’s proxy map reference set.
                        // Step 10. Return proxyMap.
                        .map(|bottle_id| StorageProxyMap {
                            bottle_id,
                            handle: ClientStorageThreadHandle::new(self.sender.clone()),
                        });
                    let _ = sender.send(result.map_err(|e| format!("{:?}", e)));
                },
                ClientStorageThreadMessage::CreateDatabase {
                    bottle_id,
                    name,
                    sender,
                } => {
                    let result = self.engine.create_database(bottle_id, name);
                    let _ = sender.send(result.map_err(|e| format!("{:?}", e)));
                },
                ClientStorageThreadMessage::DeleteDatabase {
                    bottle_id,
                    name,
                    sender,
                } => {
                    let result = self.engine.delete_database(bottle_id, name);
                    let _ = sender.send(result.map_err(|e| format!("{:?}", e)));
                },
                ClientStorageThreadMessage::Persisted { origin, sender } => {
                    let result = local_storage_origin(&origin)
                        .and_then(|origin| self.engine.persisted(&origin));
                    let _ = sender.send(result);
                },
                ClientStorageThreadMessage::Persist {
                    origin,
                    permission_granted,
                    sender,
                } => {
                    let result = local_storage_origin(&origin)
                        .and_then(|origin| self.engine.persist(&origin, permission_granted));
                    let _ = sender.send(result);
                },
                ClientStorageThreadMessage::Estimate { origin, sender } => {
                    let result = local_storage_origin(&origin)
                        .and_then(|origin| self.engine.estimate(&origin));
                    let _ = sender.send(result);
                },
                ClientStorageThreadMessage::NewConnection {
                    storage_key,
                    client,
                } => self.add_client_storage_connection(storage_key, client),
                ClientStorageThreadMessage::Exit(sender) => {
                    let _ = sender.send(());
                    break;
                },
            }
        }
    }

    /// Creates the thread's end of a connection that the constellation
    /// approved, and sends it to the client.
    fn add_client_storage_connection(
        &mut self,
        storage_key: StorageKey,
        client: GenericCallback<ToClient>,
    ) {
        // If the client is already gone, a disconnect is queued and the
        // connection removed again.
        let Some(id) = self.acceptor.accept(&client) else {
            return;
        };
        let origin = self.origin_state(storage_key);
        self.client_storage_connections
            .insert(id, ClientStorageConnection { origin, client });
    }

    /// Returns the state of `storage_key`, creating it if no client of it is
    /// alive.
    fn origin_state(&mut self, storage_key: StorageKey) -> Rc<OriginState> {
        if let Some(origin) = self.origins.get(&storage_key).and_then(Weak::upgrade) {
            return origin;
        }
        let origin = Rc::new(OriginState {
            serialized_origin: storage_key.serialize(),
            storage_key: storage_key.clone(),
        });
        self.origins.insert(storage_key, Rc::downgrade(&origin));
        origin
    }

    /// The client is done or gone, release everything kept for it, including
    /// the state of its storage key if it was the last client of it.
    fn remove_client_storage_connection(&mut self, id: ConnectionId, reason: DestroyReason) {
        let Some(connection) = self.client_storage_connections.remove(&id) else {
            return;
        };
        let storage_key = connection.origin.storage_key.clone();
        connection.destroy(reason);
        if self
            .origins
            .get(&storage_key)
            .is_some_and(|origin| origin.strong_count() == 0)
        {
            self.origins.remove(&storage_key);
        }
    }

    fn handle_request(&mut self, connection: ConnectionId, id: RequestId, request: Request) {
        // Requests can still arrive for a connection that was just removed.
        let Some(connection) = self.client_storage_connections.get(&connection) else {
            return;
        };
        let response = match request {
            Request::StorageManager(request) => Response::StorageManager(
                handle_storage_manager_request(&mut self.engine, &connection.origin, request),
            ),
        };
        let _ = connection.client.send(ToClient::Response { id, response });
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::rc::Rc;

    use servo_base::generic_channel;
    use servo_url::ServoUrl;
    use storage_traits::client_storage::StorageKey;
    use storage_traits::client_storage::connection::ClientStorageConnection;
    use vedro::SqliteEngine;

    use super::{
        ClientStorageThread, ClientStorageThreadFactory, ClientStorageThreadHandle,
        ClientStorageThreadMessage, ConnectionEvent, DestroyReason, Event,
    };
    use crate::DataDirectory;

    fn storage_key(url: &str) -> StorageKey {
        StorageKey::new(ServoUrl::parse(url).unwrap().origin()).unwrap()
    }

    /// Connections with the same storage key share its state, which goes away
    /// with the last of them.
    #[test]
    fn test_origin_state_lives_as_long_as_its_connections() {
        let storage_directory = DataDirectory::temporary_with_fallback(None);
        let (sender, receiver) = generic_channel::channel().unwrap();
        let engine = SqliteEngine::memory(storage_directory.path().to_owned()).unwrap();
        let mut thread = ClientStorageThread::new(sender, receiver, engine);

        let mut connect = |url: &str| {
            let (connection, client) = ClientStorageConnection::new().unwrap();
            thread.add_client_storage_connection(storage_key(url), client);
            connection
        };
        let first = connect("https://example.com");
        let second = connect("https://example.com");
        let other = connect("https://example.org");

        let example = thread.origins[&storage_key("https://example.com")]
            .upgrade()
            .unwrap();
        assert_eq!(Rc::strong_count(&example), 3);
        assert_eq!(thread.origins.len(), 2);
        drop(example);

        let disconnect = |thread: &mut ClientStorageThread<SqliteEngine>,
                          connection: ClientStorageConnection| {
            drop(connection);
            let Event::Connection(ConnectionEvent::Destroyed(id, DestroyReason::ClientGone)) =
                thread.next_event()
            else {
                panic!("Expected the client to be gone");
            };
            thread.remove_client_storage_connection(id, DestroyReason::ClientGone);
        };
        disconnect(&mut thread, first);
        assert!(
            thread
                .origins
                .contains_key(&storage_key("https://example.com"))
        );
        disconnect(&mut thread, second);
        assert!(
            !thread
                .origins
                .contains_key(&storage_key("https://example.com"))
        );
        assert_eq!(thread.origins.len(), 1);
        disconnect(&mut thread, other);
        assert!(thread.origins.is_empty());
    }

    /// A connection that is closed is released right away, while the client
    /// still holds its end.
    #[test]
    fn test_closed_connection_is_released_before_it_is_dropped() {
        let storage_directory = DataDirectory::temporary_with_fallback(None);
        let (sender, receiver) = generic_channel::channel().unwrap();
        let engine = SqliteEngine::memory(storage_directory.path().to_owned()).unwrap();
        let mut thread = ClientStorageThread::new(sender, receiver, engine);

        let (connection, client) = ClientStorageConnection::new().unwrap();
        thread.add_client_storage_connection(storage_key("https://example.com"), client);
        connection.close();

        let Event::Connection(ConnectionEvent::Destroyed(id, DestroyReason::Closed)) =
            thread.next_event()
        else {
            panic!("Expected the close");
        };
        thread.remove_client_storage_connection(id, DestroyReason::Closed);
        assert!(thread.client_storage_connections.is_empty());
        assert!(thread.origins.is_empty());

        // Dropping the client's end afterwards doesn't end the connection a
        // second time.
        drop(connection);
        assert!(thread.events.try_recv().is_err());
    }

    /// <https://github.com/servo/servo/issues/49656>
    #[test]
    fn test_temporary_storage_directory_removed_on_drop() {
        let storage_directory = DataDirectory::temporary_with_fallback(None);
        let directory = storage_directory.path();
        let handle =
            <ClientStorageThreadHandle as ClientStorageThreadFactory>::new(&storage_directory);

        // Shut the thread down the way the constellation does before Servo
        // drops its data directories: send Exit and wait for the reply.
        // Dropping the handle alone doesn't stop the thread, which keeps a
        // sender of its own, so it could still be creating its files.
        let (sender, receiver) = generic_channel::channel().unwrap();
        handle
            .send(ClientStorageThreadMessage::Exit(sender))
            .unwrap();
        receiver.recv().unwrap();

        drop(storage_directory);
        assert!(matches!(fs::read_dir(directory), std::io::Result::Err(_)));
    }
}
