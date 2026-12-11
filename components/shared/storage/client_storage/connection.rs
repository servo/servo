/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Client storage connection protocol.
//!
//! This specializes the generic connection mechanism in [`crate::connection`]
//! with client-storage-specific request and response types.

use serde::{Deserialize, Serialize};

pub use crate::connection::RequestId;
use crate::connection::{self, Connection, Protocol};

/// The protocol of client storage connections.
#[derive(Debug)]
pub struct ClientStorageProtocol;

impl Protocol for ClientStorageProtocol {
    type Request = Request;
    type Response = Response;
}

/// The client end of a client storage connection.
pub type ClientStorageConnection = Connection<ClientStorageProtocol>;

/// Messages from a client to the client storage thread.
pub type ToBackend = connection::ToBackend<ClientStorageProtocol>;

/// Messages from the client storage thread to a client.
pub type ToClient = connection::ToClient<ClientStorageProtocol>;

#[derive(Debug, Deserialize, Serialize)]
pub enum Request {
    StorageManager(StorageManagerRequest),
}

#[derive(Debug, Deserialize, Serialize)]
pub enum Response {
    StorageManager(StorageManagerResponse),
}

/// <https://storage.spec.whatwg.org/#storagemanager>
#[derive(Debug, Deserialize, Serialize)]
pub enum StorageManagerRequest {
    Persisted,
    Persist { permission_granted: bool },
    Estimate,
}

#[derive(Debug, Deserialize, Serialize)]
pub enum StorageManagerResponse {
    Persisted(Result<bool, String>),
    Persist(Result<bool, String>),
    /// Usage and quota.
    Estimate(Result<(u64, u64), String>),
}
