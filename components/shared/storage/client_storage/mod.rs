/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Client storage communication with the client storage thread.
//!
//! A client (for example a global in script) opens one connection and uses it
//! for all of its storage requests. The connection is associated with a single
//! [`StorageKey`], which is approved by an authority such as the constellation
//! when the connection is established. Individual requests therefore don't
//! carry an origin.
//!
//! Opening a connection works like this:
//!
//! 1. The client creates its end with
//!    [`connection::ClientStorageConnection::new`] and sends the returned
//!    [`connection::ToClient`] callback, together with its origin, to an
//!    authority such as the constellation.
//! 2. The authority checks the origin and forwards the callback and approved
//!    storage key to the client storage thread.
//! 3. The client storage thread creates its own end and sends it back with
//!    [`connection::ToClient::Connected`].
//!
//! Once established, requests go directly to the client storage thread.
//! When the client is torn down, it closes the connection, and the client
//! storage thread releases what it keeps for it. See [`crate::connection`]
//! for how connections work in general.

use std::ops::{Deref, DerefMut};
use std::path::PathBuf;

use malloc_size_of_derive::MallocSizeOf;
use serde::{Deserialize, Serialize};
use servo_base::generic_channel::{
    self, GenericCallback, GenericReceiver, GenericSender, SendResult,
};
use servo_base::id::WebViewId;
use servo_url::ImmutableOrigin;
pub use vedro_types::{BucketMode, StorageIdentifier, StorageType};

use crate::client_storage::connection::ToClient;

pub mod connection;

#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct ClientStorageThreadHandle {
    sender: GenericSender<ClientStorageThreadMessage>,
}

impl ClientStorageThreadHandle {
    pub fn new(sender: GenericSender<ClientStorageThreadMessage>) -> Self {
        ClientStorageThreadHandle { sender }
    }

    pub fn obtain_a_storage_bottle_map(
        &self,
        storage_type: StorageType,
        webview: Option<WebViewId>,
        storage_identifier: StorageIdentifier,
        origin: ImmutableOrigin,
    ) -> GenericReceiver<Result<StorageProxyMap, String>> {
        let (sender, receiver) = generic_channel::channel().unwrap();
        let message = ClientStorageThreadMessage::ObtainBottleMap {
            storage_type,
            webview,
            storage_identifier,
            origin,
            sender,
        };
        self.sender.send(message).unwrap();
        receiver
    }

    pub fn create_database(
        &self,
        bottle_id: i64,
        name: String,
    ) -> GenericReceiver<Result<(PathBuf, bool), String>> {
        let (sender, receiver) = generic_channel::channel().unwrap();
        let message = ClientStorageThreadMessage::CreateDatabase {
            bottle_id,
            name,
            sender,
        };
        self.sender.send(message).unwrap();
        receiver
    }

    pub fn delete_database(
        &self,
        bottle_id: i64,
        name: String,
    ) -> GenericReceiver<Result<(), String>> {
        let (sender, receiver) = generic_channel::channel().unwrap();
        let message = ClientStorageThreadMessage::DeleteDatabase {
            bottle_id,
            name,
            sender,
        };
        self.sender.send(message).unwrap();
        receiver
    }

    pub fn persisted(
        &self,
        origin: ImmutableOrigin,
        sender: GenericCallback<Result<bool, String>>,
    ) -> SendResult {
        self.sender
            .send(ClientStorageThreadMessage::Persisted { origin, sender })
    }

    pub fn persist(
        &self,
        origin: ImmutableOrigin,
        permission_granted: bool,
        sender: GenericCallback<Result<bool, String>>,
    ) -> SendResult {
        self.sender.send(ClientStorageThreadMessage::Persist {
            origin,
            permission_granted,
            sender,
        })
    }

    pub fn estimate(
        &self,
        origin: ImmutableOrigin,
        sender: GenericCallback<Result<(u64, u64), String>>,
    ) -> SendResult {
        self.sender
            .send(ClientStorageThreadMessage::Estimate { origin, sender })
    }
}

impl From<ClientStorageThreadHandle> for GenericSender<ClientStorageThreadMessage> {
    fn from(handle: ClientStorageThreadHandle) -> Self {
        handle.sender
    }
}

impl From<GenericSender<ClientStorageThreadMessage>> for ClientStorageThreadHandle {
    fn from(sender: GenericSender<ClientStorageThreadMessage>) -> Self {
        ClientStorageThreadHandle::new(sender)
    }
}

impl Deref for ClientStorageThreadHandle {
    type Target = GenericSender<ClientStorageThreadMessage>;

    fn deref(&self) -> &Self::Target {
        &self.sender
    }
}

impl DerefMut for ClientStorageThreadHandle {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.sender
    }
}

/// <https://storage.spec.whatwg.org/#storage-key>
///
/// A storage key is currently just a tuple origin. It can only be obtained for
/// origins that are allowed to use storage, see [`StorageKey::new`].
#[derive(Clone, Debug, Deserialize, Eq, Hash, MallocSizeOf, PartialEq, Serialize)]
pub struct StorageKey {
    origin: ImmutableOrigin,
}

impl StorageKey {
    /// <https://storage.spec.whatwg.org/#obtain-a-storage-key>
    ///
    /// Returns `None` if the origin can not obtain a storage key.
    pub fn new(origin: ImmutableOrigin) -> Option<StorageKey> {
        // Step 1. Let key be the result of running obtain a storage key for
        // non-storage purposes with environment.

        // Step 2. If key’s origin is an opaque origin, then return failure.
        if !origin.is_tuple() {
            return None;
        }

        // Step 3. If the user has disabled storage, then return failure.
        // Note: not implemented.

        // Step 4. Return key.
        Some(StorageKey { origin })
    }

    pub fn origin(&self) -> &ImmutableOrigin {
        &self.origin
    }

    /// The serialization used by the client storage registry.
    pub fn serialize(&self) -> String {
        self.origin.ascii_serialization().into_owned()
    }
}

/// <https://storage.spec.whatwg.org/#storage-proxy-map>
#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct StorageProxyMap {
    pub bottle_id: i64,
    pub handle: ClientStorageThreadHandle,
}

#[derive(Debug, Deserialize, Serialize)]
pub enum ClientStorageThreadMessage {
    ObtainBottleMap {
        storage_type: StorageType,
        webview: Option<WebViewId>,
        storage_identifier: StorageIdentifier,
        origin: ImmutableOrigin,
        sender: GenericSender<Result<StorageProxyMap, String>>,
    },
    CreateDatabase {
        bottle_id: i64,
        name: String,
        /// Boolean stands for "created".
        sender: GenericSender<Result<(PathBuf, bool), String>>,
    },
    DeleteDatabase {
        bottle_id: i64,
        name: String,
        sender: GenericSender<Result<(), String>>,
    },
    Persisted {
        origin: ImmutableOrigin,
        sender: GenericCallback<Result<bool, String>>,
    },
    Persist {
        origin: ImmutableOrigin,
        permission_granted: bool,
        sender: GenericCallback<Result<bool, String>>,
    },
    Estimate {
        origin: ImmutableOrigin,
        sender: GenericCallback<Result<(u64, u64), String>>,
    },
    /// Sent after an authority, such as the constellation, approves
    /// `storage_key` for a new connection. Tests may send this directly.
    /// `client` is the client's end of the connection.
    NewConnection {
        storage_key: StorageKey,
        client: GenericCallback<ToClient>,
    },
    Exit(GenericSender<()>),
}
