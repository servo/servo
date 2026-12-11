/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
use std::thread;

use log::warn;
use servo_base::generic_channel::{self, GenericReceiver, GenericSender};
use servo_base::id::{BrowsingContextId, WebViewId};
use servo_url::ImmutableOrigin;
use storage_traits::client_storage::{
    ClientStorageThreadHandle, ClientStorageThreadMessage, StorageKey, StorageProxyMap, StorageType,
};
use vedro::{ClientStorageError, RegistryEngine, Shed, SqliteEngine};

use crate::DataDirectory;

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
    receiver: GenericReceiver<ClientStorageThreadMessage>,
    sender: GenericSender<ClientStorageThreadMessage>,
    engine: E,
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
        ClientStorageThread {
            sender,
            receiver,
            engine,
        }
    }

    pub fn start(&mut self) {
        while let Ok(message) = self.receiver.recv() {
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
                ClientStorageThreadMessage::Exit(sender) => {
                    let _ = sender.send(());
                    break;
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use servo_base::generic_channel;

    use super::{
        ClientStorageThreadFactory, ClientStorageThreadHandle, ClientStorageThreadMessage,
    };
    use crate::DataDirectory;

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
