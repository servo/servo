/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use malloc_size_of_derive::MallocSizeOf;
use net_traits::request::{RequestBuilder, RequestClient};
use net_traits::response::{OpaqueResponseBody, Response};
use serde::{Deserialize, Serialize};
use servo_base::generic_channel::{GenericCallback, GenericSender, SendResult};
use servo_url::ImmutableOrigin;

use crate::client_storage::{StorageKey, StorageProxyMap};

#[derive(Debug, Deserialize, Serialize)]
pub enum CacheStorageError<T> {
    Internal(T),
}

#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct CacheStorageThreadHandle {
    sender: GenericSender<CacheStorageThreadMessage>,
}

impl CacheStorageThreadHandle {
    pub fn new(sender: GenericSender<CacheStorageThreadMessage>) -> Self {
        CacheStorageThreadHandle { sender }
    }
}

impl From<CacheStorageThreadHandle> for GenericSender<CacheStorageThreadMessage> {
    fn from(handle: CacheStorageThreadHandle) -> Self {
        handle.sender
    }
}

impl From<GenericSender<CacheStorageThreadMessage>> for CacheStorageThreadHandle {
    fn from(sender: GenericSender<CacheStorageThreadMessage>) -> Self {
        CacheStorageThreadHandle::new(sender)
    }
}

impl Deref for CacheStorageThreadHandle {
    type Target = GenericSender<CacheStorageThreadMessage>;

    fn deref(&self) -> &Self::Target {
        &self.sender
    }
}

impl DerefMut for CacheStorageThreadHandle {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.sender
    }
}

/// <https://w3c.github.io/ServiceWorker/#dictdef-cachequeryoptions>
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct CacheQueryOptions {
    pub ignore_search: bool,
    pub ignore_method: bool,
    pub ignore_vary: bool,
}

/// <https://w3c.github.io/ServiceWorker/#dfn-relevant-request-response-list>
#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct CacheHandle {
    index: usize,
    callback: GenericCallback<(usize, CacheOperation)>,
}

impl CacheHandle {
    pub fn send(&self, operation: CacheOperation) -> SendResult {
        self.callback.send((self.index, operation))
    }
}

/// <https://w3c.github.io/ServiceWorker/#cache-storage-match>
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CacheHandles {
    pub count: usize,
    pub callback: GenericCallback<(usize, CacheOperation)>,
}

impl CacheHandles {
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-match>
    pub fn iter(&self) -> impl Iterator<Item = CacheHandle> {
        (0..self.count).map(|index| CacheHandle {
            index,
            callback: self.callback.clone(),
        })
    }
}

/// <https://w3c.github.io/ServiceWorker/#dfn-request-response-list>
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CachedResponse {
    pub response: Box<Response>,
    pub opaque_body: Option<OpaqueResponseBody>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub enum CacheMatchMode {
    /// <https://w3c.github.io/ServiceWorker/#cache-match>
    First,
    /// <https://w3c.github.io/ServiceWorker/#cache-matchall>
    All,
}

/// <https://w3c.github.io/ServiceWorker/#batch-cache-operations-algorithm>
#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum CacheBatchError {
    InvalidState,
    Type,
    Internal(String),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum CacheOperation {
    /// <https://w3c.github.io/ServiceWorker/#cache-match>
    Match {
        mode: CacheMatchMode,
        request: Option<Box<RequestBuilder>>,
        options: CacheQueryOptions,
        origin: ImmutableOrigin,
        client: Box<RequestClient>,
        callback: GenericCallback<CacheOperationResponse>,
    },
    /// <https://w3c.github.io/ServiceWorker/#cache-addAll>
    AddAll {
        entries: Vec<(RequestBuilder, Response)>,
        callback: GenericCallback<CacheOperationResponse>,
    },
    /// <https://w3c.github.io/ServiceWorker/#cache-keys>
    Keys {
        request: Option<Box<RequestBuilder>>,
        options: CacheQueryOptions,
        callback: GenericCallback<CacheOperationResponse>,
    },
    /// <https://w3c.github.io/ServiceWorker/#cache-put>
    Put {
        request: Box<RequestBuilder>,
        response: Box<Response>,
        opaque_body: Option<OpaqueResponseBody>,
        callback: GenericCallback<CacheOperationResponse>,
    },
    /// <https://w3c.github.io/ServiceWorker/#cache-delete>
    Delete {
        request: Box<RequestBuilder>,
        options: CacheQueryOptions,
        callback: GenericCallback<CacheOperationResponse>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum CacheMatchError {
    CrossOriginResourcePolicy,
    Storage(String),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum CacheOperationResponse {
    /// <https://w3c.github.io/ServiceWorker/#cache-match>
    MatchResult {
        mode: CacheMatchMode,
        result: Result<Vec<CachedResponse>, CacheMatchError>,
    },
    /// <https://w3c.github.io/ServiceWorker/#cache-addAll>
    AddAllResult(Result<(), CacheBatchError>),
    /// <https://w3c.github.io/ServiceWorker/#cache-keys>
    KeysResult(Result<Vec<RequestBuilder>, String>),
    /// <https://w3c.github.io/ServiceWorker/#cache-put>
    PutResult(Result<(), String>),
    /// <https://w3c.github.io/ServiceWorker/#cache-delete>
    DeleteResult(Result<bool, String>),
}

/// <https://webidl.spec.whatwg.org/#idl-DOMString>
pub type CacheName = Arc<[u16]>;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum CacheStorageThreadMessage {
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-match>
    CachesForMatch {
        storage_key: StorageKey,
        cache_name: Option<CacheName>,
        callback: GenericCallback<Result<CacheHandles, String>>,
    },
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-has>
    HasCache {
        storage_key: StorageKey,
        cache_name: CacheName,
        proxy: StorageProxyMap,
        callback: GenericCallback<CacheStorageThreadResponse>,
    },
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-open>
    OpenCache {
        storage_key: StorageKey,
        cache_name: CacheName,
        proxy: StorageProxyMap,
        callback: GenericCallback<CacheStorageThreadResponse>,
    },
    DeleteCache {
        storage_key: StorageKey,
        cache_name: CacheName,
        proxy: StorageProxyMap,
        callback: GenericCallback<CacheStorageThreadResponse>,
    },
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-keys>
    CacheNames {
        storage_key: StorageKey,
        callback: GenericCallback<CacheStorageThreadResponse>,
    },
    Exit(GenericSender<()>),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum CacheStorageThreadResponse {
    HasCacheResult(Result<bool, String>),
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-open>
    OpenCacheResult(Result<CacheHandle, String>),
    DeleteCacheResult(Result<bool, String>),
    CacheNames(Vec<CacheName>),
}
