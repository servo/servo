/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The backend's end of connections, see [`storage_traits::connection`].
//!
//! A backend thread accepts connections with an [`Acceptor`]. The backend's
//! end of each connection is a callback that only queues what arrives, on
//! whichever thread reads it, as a [`ConnectionEvent`] for the backend thread.
//! All connections of a thread share one queue:
//!
//! ```text
//!  Connection A       Connection B       Connection C
//!       |                  |                  |
//!       v                  v                  v
//!    Callback A         Callback B         Callback C
//!       |                  |                  |
//!       +------------------+------------------+
//!                          |
//!                          v
//!                  Shared event queue
//!                          |
//!                          v
//!                   Backend thread
//! ```
//!
//! The backend processes events from all connections through one queue,
//! preserving message order within each connection. When a client drops its
//! end, including when its process dies, the callback is dropped and queues a
//! disconnect after that connection's earlier messages.
//!
//! What a backend keeps for a connection, and how it handles the messages, is
//! up to the backend.

use crossbeam_channel::Sender;
use log::warn;
use servo_base::generic_channel::GenericCallback;
use storage_traits::connection::{Protocol, RequestId, ToBackend, ToClient};

/// Identifies a connection within a backend thread. Never sent to clients.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ConnectionId(u64);

/// Queued for a backend thread by the backend's end of one of its connections.
pub(crate) enum ConnectionEvent<P: Protocol> {
    Request {
        connection: ConnectionId,
        id: RequestId,
        request: P::Request,
    },
    /// The client's end was dropped, after the requests that came before.
    Disconnected(ConnectionId),
}

/// Reports a disconnect when the backend's end of a connection is dropped.
struct DisconnectOnDrop<P: Protocol> {
    id: ConnectionId,
    events: Sender<ConnectionEvent<P>>,
}

impl<P: Protocol> Drop for DisconnectOnDrop<P> {
    fn drop(&mut self) {
        let _ = self.events.send(ConnectionEvent::Disconnected(self.id));
    }
}

/// Creates the backend's end of connections for one backend thread.
pub(crate) struct Acceptor<P: Protocol> {
    events: Sender<ConnectionEvent<P>>,
    next_id: u64,
}

impl<P: Protocol> Acceptor<P> {
    /// Creates an acceptor whose connections queue their events on `events`.
    pub(crate) fn new(events: Sender<ConnectionEvent<P>>) -> Acceptor<P> {
        Acceptor { events, next_id: 0 }
    }

    /// Creates the backend's end of a new connection and sends it to `client`,
    /// and returns the connection's id. If the client is already gone, the
    /// backend's end is dropped right away, which queues a disconnect for the
    /// id.
    ///
    /// Returns `None` if the backend's end can't be created.
    pub(crate) fn accept(&mut self, client: &GenericCallback<ToClient<P>>) -> Option<ConnectionId> {
        let id = ConnectionId(self.next_id);
        self.next_id += 1;

        // The callback only queues messages for the backend thread. It runs
        // where messages are read: on the IPC router thread in multiprocess
        // mode, or on the client's thread otherwise.
        let events = self.events.clone();
        let disconnect_on_drop = DisconnectOnDrop {
            id,
            events: self.events.clone(),
        };
        let to_backend = GenericCallback::new(move |message| {
            let _ = &disconnect_on_drop;
            match message {
                Ok(ToBackend::Request {
                    id: request_id,
                    request,
                }) => {
                    let _ = events.send(ConnectionEvent::Request {
                        connection: id,
                        id: request_id,
                        request,
                    });
                },
                Err(error) => warn!("Invalid message on a connection: {error:?}"),
            }
        });
        let to_backend = match to_backend {
            Ok(to_backend) => to_backend,
            Err(error) => {
                warn!("Failed to create the backend's end of a connection: {error:?}");
                return None;
            },
        };
        let _ = client.send(ToClient::Connected { to_backend });
        Some(id)
    }
}
