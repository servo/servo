/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Generic bidirectional connections between clients and storage backends.
//!
//! A client opens a connection for the requests of a [`Protocol`]. The
//! protocol defines the request and response types, while the connection
//! handles queuing, matching responses to requests, and its own lifetime.
//! How a connection is established and what it is associated with are up to
//! its user.
//!
//! Both directions use callbacks. The minimum connection flow is:
//!
//! ```text
//!           Client                              Backend
//!              |                                   |
//!      Connection::new()                           |
//!              |                                   |
//!              |  ToClient callback                |
//!              |---------------------------------->|
//!              |                                   |
//!              |  Connected(ToBackend callback)    |
//!              |<----------------------------------|
//!              |                                   |
//!              |  Request(id, request)             |
//!              |---------------------------------->|
//!              |                                   |
//!              |  Response(id, response)           |
//!              |<----------------------------------|
//!              |                                   |
//!     Connection::close()                          |
//!              |                                   |
//!              |  Close                            |
//!              |---------------------------------->|
//!              |                                   |
//! ```
//!
//! This shows only the minimum flow. Higher-level components, such as the
//! constellation, may be involved in approving, mediating, or routing a
//! connection. The generic mechanism does not prescribe how connections are
//! established or authorized.
//!
//! The client creates its end with [`Connection::new`] and passes the returned
//! [`ToClient`] callback to the backend. The backend creates its own
//! [`ToBackend`] callback and returns it in [`ToClient::Connected`].
//!
//! Requests made before the connection is established are queued and sent in
//! order once connected. Responses are matched by [`RequestId`], so no
//! separate channel is needed for each request.
//!
//! A client that is done closes its connection with [`Connection::close`].
//! Requests sent before the close still get their responses, while new
//! requests fail right away. The backend releases its connection state when it
//! gets to the close, without waiting for the client's end to be dropped.
//!
//! When either side goes away without closing, the callback it holds for the
//! other side is dropped. The backend can then release its connection state,
//! while the client fails the requests still awaiting a response.
//!
//! The mechanism is independent of any particular storage API. Client storage
//! uses it to communicate with the client storage thread, but other APIs, such
//! as IndexedDB, can use it with their own protocols and connection setup.

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt::Debug;
use std::sync::{Arc, Mutex};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use servo_base::generic_channel::{GenericCallback, SendError};

/// The messages a connection carries.
pub trait Protocol: Debug + 'static {
    type Request: Debug + DeserializeOwned + Send + Serialize + 'static;
    type Response: Debug + DeserializeOwned + Send + Serialize + 'static;
}

/// Identifies a request on a connection. Only unique within that connection.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct RequestId(u64);

/// Messages from a client to the backend.
#[derive(Debug, Deserialize, Serialize)]
#[serde(bound = "")]
pub enum ToBackend<P: Protocol> {
    Request {
        id: RequestId,
        request: P::Request,
    },
    /// The client is done with the connection, see [`Connection::close`].
    Close,
}

/// Messages from the backend to a client.
#[derive(Debug, Deserialize, Serialize)]
#[serde(bound = "")]
pub enum ToClient<P: Protocol> {
    /// The connection was accepted; requests can be sent to `to_backend`.
    Connected {
        to_backend: GenericCallback<ToBackend<P>>,
    },
    Response {
        id: RequestId,
        response: P::Response,
    },
}

type ResponseHandler<P> = Box<dyn FnOnce(Result<<P as Protocol>::Response, String>) + Send>;

const CLOSED: &str = "Connection closed";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    Open,
    /// No new requests can be sent, but responses to earlier ones can still
    /// arrive.
    Closing,
    Closed,
}

struct State<P: Protocol> {
    /// The backend's end, once connected.
    to_backend: Option<GenericCallback<ToBackend<P>>>,
    /// Messages sent before the connection was established, in order.
    queued: Vec<ToBackend<P>>,
    handlers: HashMap<RequestId, ResponseHandler<P>>,
    status: Status,
}

impl<P: Protocol> Default for State<P> {
    fn default() -> Self {
        State {
            to_backend: None,
            queued: Vec::new(),
            handlers: HashMap::new(),
            status: Status::Open,
        }
    }
}

impl<P: Protocol> State<P> {
    /// Marks the connection closed and returns the handlers that are still
    /// waiting.
    fn close(&mut self) -> Vec<ResponseHandler<P>> {
        self.status = Status::Closed;
        self.to_backend = None;
        self.queued.clear();
        self.handlers.drain().map(|(_, handler)| handler).collect()
    }
}

/// Fails the given handlers. Must be called without holding the state's lock.
fn fail<P: Protocol>(handlers: Vec<ResponseHandler<P>>) {
    for handler in handlers {
        handler(Err(CLOSED.to_owned()));
    }
}

/// Closes the connection when the backend drops its end of it (or never
/// accepts it), which drops the callback that owns this.
struct CloseOnDrop<P: Protocol>(Arc<Mutex<State<P>>>);

impl<P: Protocol> Drop for CloseOnDrop<P> {
    fn drop(&mut self) {
        let handlers = self.0.lock().expect("poisoned").close();
        fail::<P>(handlers);
    }
}

/// The client end of a connection.
///
/// Dropping it closes the connection.
pub struct Connection<P: Protocol> {
    state: Arc<Mutex<State<P>>>,
    next_request_id: Cell<u64>,
}

impl<P: Protocol> Connection<P> {
    /// Creates the client end of a connection. The returned callback must be
    /// given to the backend.
    pub fn new() -> Result<(Connection<P>, GenericCallback<ToClient<P>>), SendError> {
        let state = Arc::new(Mutex::new(State::default()));
        let close_on_drop = CloseOnDrop(state.clone());
        let client = GenericCallback::new(move |message| {
            let state = &close_on_drop.0;
            match message {
                Ok(ToClient::Connected { to_backend }) => {
                    let mut state = state.lock().expect("poisoned");
                    if state.status == Status::Closed {
                        // Dropping `to_backend` tells the backend.
                        return;
                    }
                    // Send what was queued while holding the lock, so that new
                    // requests can't overtake it.
                    let queued = std::mem::take(&mut state.queued);
                    if queued
                        .into_iter()
                        .any(|message| to_backend.send(message).is_err())
                    {
                        let handlers = state.close();
                        drop(state);
                        fail::<P>(handlers);
                        return;
                    }
                    if state.status == Status::Open {
                        state.to_backend = Some(to_backend);
                    }
                },
                Ok(ToClient::Response { id, response }) => {
                    let handler = state.lock().expect("poisoned").handlers.remove(&id);
                    if let Some(handler) = handler {
                        handler(Ok(response));
                    }
                },
                // The connection can't be trusted anymore.
                Err(_) => {
                    let handlers = state.lock().expect("poisoned").close();
                    fail::<P>(handlers);
                },
            }
        })?;
        let connection = Connection {
            state,
            next_request_id: Cell::new(0),
        };
        Ok((connection, client))
    }

    /// Sends `request` and calls `handler` with the response, or with an error
    /// if the connection is closed before a response arrives.
    ///
    /// The handler is called on whichever thread receives the response, so it
    /// should not do more than queue a task.
    pub fn send_request<F>(&self, request: P::Request, handler: F)
    where
        F: FnOnce(Result<P::Response, String>) + Send + 'static,
    {
        let id = RequestId(self.next_request_id.get());
        self.next_request_id.set(id.0 + 1);
        let message = ToBackend::Request { id, request };

        let mut state = self.state.lock().expect("poisoned");
        if state.status != Status::Open {
            drop(state);
            handler(Err(CLOSED.to_owned()));
            return;
        }
        state.handlers.insert(id, Box::new(handler));
        let sent = match &state.to_backend {
            Some(to_backend) => to_backend.send(message).is_ok(),
            None => {
                state.queued.push(message);
                true
            },
        };
        if !sent {
            let handlers = state.close();
            drop(state);
            fail::<P>(handlers);
        }
    }

    /// Closes the connection cleanly, for example when the client is torn
    /// down.
    ///
    /// Requests sent before still get their responses. New requests fail right
    /// away. The backend releases everything it keeps for the connection once
    /// it gets to the close, without waiting for this object to be dropped.
    pub fn close(&self) {
        let mut state = self.state.lock().expect("poisoned");
        if state.status != Status::Open {
            return;
        }
        state.status = Status::Closing;
        match state.to_backend.take() {
            // Dropping `to_backend` afterwards is fine: the close arrives
            // before the disconnect.
            Some(to_backend) => {
                if to_backend.send(ToBackend::Close).is_err() {
                    let handlers = state.close();
                    drop(state);
                    fail::<P>(handlers);
                }
            },
            // Sent when the connection is established, after the queued
            // requests.
            None => state.queued.push(ToBackend::Close),
        }
    }
}

impl<P: Protocol> Drop for Connection<P> {
    fn drop(&mut self) {
        // Dropping the backend's end tells it that the client went away.
        // Nobody is waiting for the remaining responses anymore.
        let _handlers = self.state.lock().expect("poisoned").close();
    }
}
