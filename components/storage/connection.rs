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
//! preserving message order within each connection. The end of a connection is
//! queued once, as [`ConnectionEvent::Destroyed`], after that connection's
//! earlier messages: when the client closes the connection, or when the
//! client's end is dropped without closing first, including when its process
//! dies.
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
    /// The connection ended, after the requests that came before. Queued once
    /// per connection.
    Destroyed(ConnectionId, DestroyReason),
}

/// Why a connection ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DestroyReason {
    /// The client closed the connection.
    Closed,
    /// The client's end was dropped without closing first, for example because
    /// its process died.
    ClientGone,
}

/// Queues the end of a connection, once: when the client closes it, or when the
/// backend's end is dropped.
struct DestroyOnDrop<P: Protocol> {
    id: ConnectionId,
    events: Sender<ConnectionEvent<P>>,
    destroyed: bool,
}

impl<P: Protocol> DestroyOnDrop<P> {
    fn destroy(&mut self, reason: DestroyReason) {
        if !self.destroyed {
            self.destroyed = true;
            let _ = self
                .events
                .send(ConnectionEvent::Destroyed(self.id, reason));
        }
    }
}

impl<P: Protocol> Drop for DestroyOnDrop<P> {
    fn drop(&mut self) {
        self.destroy(DestroyReason::ClientGone);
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
        let mut destroy_on_drop = DestroyOnDrop {
            id,
            events: self.events.clone(),
            destroyed: false,
        };
        let to_backend = GenericCallback::new(move |message| {
            match message {
                // Nothing is expected after a close.
                Ok(_) if destroy_on_drop.destroyed => {},
                Ok(ToBackend::Request {
                    id: request_id,
                    request,
                }) => {
                    let _ = destroy_on_drop.events.send(ConnectionEvent::Request {
                        connection: id,
                        id: request_id,
                        request,
                    });
                },
                Ok(ToBackend::Close) => destroy_on_drop.destroy(DestroyReason::Closed),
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
