/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::collections::HashMap;
use std::fmt::Debug;
use std::sync::Arc;
use std::thread;

use crossbeam_channel::{Receiver, Sender, select, unbounded};
use http::Method;
use indexmap::IndexMap;
use log::error;
use net_traits::fetch::headers::{get_decode_and_split_header_name, get_value_from_header_list};
use net_traits::fetch::{
    CrossOriginResourcePolicy, ForNavigation, cross_origin_resource_policy_check,
};
use net_traits::request::{Origin, RequestBuilder, RequestClient};
use net_traits::response::{Response, ResponseType};
use servo_base::generic_channel::{
    self, GenericCallback, GenericReceiver, GenericSender, RoutedReceiver,
};
use servo_url::ImmutableOrigin;
use storage_traits::cache_storage::{
    CacheBatchError, CacheHandle, CacheHandles, CacheMatchError, CacheMatchMode, CacheName,
    CacheOperation, CacheOperationResponse, CacheQueryOptions, CacheStorageError,
    CacheStorageThreadHandle, CacheStorageThreadMessage, CacheStorageThreadResponse,
    CachedResponse,
};
use storage_traits::client_storage::{StorageKey, StorageProxyMap};
use url::Position;

trait CacheStorageEngine {
    type Error: Debug;

    /// Runs a queued operation or releases a cache after its last reference is dropped.
    fn handle_event(&mut self, event: CacheEvent);

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-match>
    fn caches_for_match(
        &self,
        storage_key: &StorageKey,
        cache_name: Option<&[u16]>,
    ) -> Result<CacheHandles, CacheStorageError<Self::Error>>;

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-has>
    fn has_cache(
        &self,
        storage_key: &StorageKey,
        cache_name: &[u16],
    ) -> Result<bool, CacheStorageError<Self::Error>>;

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-open>
    fn open_cache(
        &mut self,
        storage_key: StorageKey,
        cache_name: CacheName,
        proxy_map: &StorageProxyMap,
    ) -> Result<CacheHandle, CacheStorageError<Self::Error>>;

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-keys>
    fn cache_names(&self, storage_key: &StorageKey) -> Vec<CacheName>;

    /// <https://w3c.github.io/ServiceWorker/#dom-cachestorage-delete>
    fn delete_cache(
        &mut self,
        storage_key: &StorageKey,
        cache_name: &[u16],
        proxy_map: &StorageProxyMap,
    ) -> Result<bool, CacheStorageError<Self::Error>>;
}

/// <https://w3c.github.io/ServiceWorker/#dfn-request-response-list>
struct RequestResponseList {
    /// A list of tuples consisting of a request (a request) and a response (a response)
    list: Vec<(RequestBuilder, CachedResponse)>,
}

/// <https://w3c.github.io/ServiceWorker/#request-matches-cached-item-algorithm>
fn request_matches_cached_item(
    query: &RequestBuilder,
    request: &RequestBuilder,
    response: &Response,
    options: &CacheQueryOptions,
) -> bool {
    // Step 1: If options["ignoreMethod"] is false and request’s method is not `GET`, return false.
    if !options.ignore_method && request.method != Method::GET {
        return false;
    }

    // Step 2: Let queryURL be requestQuery’s url.
    // Step 3: Let cachedURL be request’s url.
    // Step 4: If options["ignoreSearch"] is true, then:
    // Step 4.1: Set cachedURL’s query to the empty string.
    // Step 4.2: Set queryURL’s query to the empty string.
    let end = if options.ignore_search {
        Position::AfterPath
    } else {
        Position::AfterQuery
    };
    // Step 5: If queryURL does not equal cachedURL with the exclude fragment flag set, then return
    // false.
    if query.url[..end] != request.url[..end] {
        return false;
    }

    // Step 6: If response is null, options["ignoreVary"] is true, or response’s header list does
    // not contain `Vary`, then return true.
    if options.ignore_vary {
        return true;
    }
    // Step 7: Let fieldValues be the list containing the elements corresponding to the field-values
    // of the Vary header for the value of the header with name `Vary`.
    let Some(fields) = get_decode_and_split_header_name("vary", &response.headers) else {
        return true;
    };
    // Step 8: For each fieldValue in fieldValues:
    // Step 8.1: If fieldValue matches "*", or the combined value given fieldValue and request’s
    // header list does not match the combined value given fieldValue and requestQuery’s header
    // list, then return false.
    // Step 9: Return true.
    fields.iter().all(|field| {
        field != "*" &&
            get_value_from_header_list(field, &request.headers) ==
                get_value_from_header_list(field, &query.headers)
    })
}

impl RequestResponseList {
    /// <https://w3c.github.io/ServiceWorker/#query-cache-algorithm>
    fn query_cache<'a>(
        &'a self,
        request: Option<&'a RequestBuilder>,
        options: &'a CacheQueryOptions,
    ) -> impl Iterator<Item = &'a (RequestBuilder, CachedResponse)> {
        // Step 3: If the optional argument targetStorage is omitted, set storage to the
        // relevant request response list.
        // Step 5: For each requestResponse of storage:
        self.list
            .iter()
            .filter(move |(cached_request, cached_response)| {
                // Step 5.3: If Request Matches Cached Item with requestQuery, cachedRequest,
                // cachedResponse, and options returns true, then:
                request.is_none_or(|query| {
                    request_matches_cached_item(
                        query,
                        cached_request,
                        &cached_response.response,
                        options,
                    )
                })
            })
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-matchall>
    fn match_all(
        &self,
        mode: CacheMatchMode,
        request: Option<&RequestBuilder>,
        options: &CacheQueryOptions,
        origin: ImmutableOrigin,
        client: &RequestClient,
    ) -> Result<Vec<CachedResponse>, CacheMatchError> {
        let origin = Origin::Origin(origin);
        // Step 5.1: Let responses be an empty list.
        let mut responses = Vec::new();
        // Step 5.3.1: Let requestResponses be the result of running Query Cache with r and options.
        for (_, cached) in self.query_cache(request, options) {
            if matches!(mode, CacheMatchMode::All) || responses.is_empty() {
                // Steps 5.2.1.1 and 5.3.2.1: Add a copy of requestResponse’s response to responses.
                responses.push(cached.clone());
            }
            // Step 5.4: For each response of responses:
            // Step 5.4.1: If response’s type is "opaque" and cross-origin resource policy check with
            // promise’s relevant settings object’s origin, promise’s relevant settings object, "",
            // and response’s internal response returns blocked, then reject promise with a TypeError
            // and abort these steps.
            if cached.response.response_type == ResponseType::Opaque &&
                cross_origin_resource_policy_check(
                    &origin,
                    client,
                    cached.response.actual_response(),
                    ForNavigation::No,
                ) == CrossOriginResourcePolicy::Blocked
            {
                return Err(CacheMatchError::CrossOriginResourcePolicy);
            }
        }
        Ok(responses)
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-keys>
    fn keys(
        &self,
        request: Option<&RequestBuilder>,
        options: &CacheQueryOptions,
    ) -> Vec<RequestBuilder> {
        // Step 5.3.1: Let requestResponses be the result of running Query Cache with r and
        // options.
        self.query_cache(request, options)
            // Steps 5.2.1.1 and 5.3.2.1: Add requestResponse’s request to requests.
            .map(|(cached_request, _)| cached_request.clone())
            .collect()
    }

    /// <https://w3c.github.io/ServiceWorker/#batch-cache-operations-algorithm>
    fn remove_matching(&mut self, request: &RequestBuilder, options: &CacheQueryOptions) -> bool {
        let previous_len = self.list.len();
        // Step 4.2.5.1: Set requestResponses to the result of running Query Cache with
        // operation’s request and operation’s options.
        // Step 4.2.5.2.1: Remove the item whose value matches requestResponse from cache.
        self.list.retain(|(cached_request, cached_response)| {
            !request_matches_cached_item(
                request,
                cached_request,
                &cached_response.response,
                options,
            )
        });
        self.list.len() != previous_len
    }

    /// <https://w3c.github.io/ServiceWorker/#batch-cache-operations-algorithm>
    fn validate_put(request: &RequestBuilder) -> Result<(), String> {
        // Step 4.2.6.3: If r’s url’s scheme is not one of "http" and "https", throw a TypeError.
        // Step 4.2.6.4: If r’s method is not `GET`, throw a TypeError.
        if !matches!(request.url.scheme(), "http" | "https") || request.method != Method::GET {
            return Err("Cache.put requires an HTTP(S) GET request".into());
        }
        Ok(())
    }

    /// <https://w3c.github.io/ServiceWorker/#batch-cache-operations-algorithm>
    fn put(&mut self, request: RequestBuilder, response: CachedResponse) {
        // Step 4.2.6.6: Set requestResponses to the result of running Query Cache with operation’s
        // request.
        // Step 4.2.6.7.1: Remove the item whose value matches requestResponse from cache.
        self.remove_matching(&request, &CacheQueryOptions::default());
        // Step 4.2.6.8: Append operation’s request/operation’s response to cache.
        self.list.push((request, response));
    }

    /// <https://w3c.github.io/ServiceWorker/#batch-cache-operations-algorithm>
    fn add_all(&mut self, entries: Vec<(RequestBuilder, Response)>) -> Result<(), CacheBatchError> {
        let options = CacheQueryOptions::default();
        for (index, (request, _)) in entries.iter().enumerate() {
            // Step 4.2.3: If the result of running Query Cache with operation’s request,
            // operation’s options, and addedItems is not empty, throw an "InvalidStateError"
            // DOMException.
            if entries[..index].iter().any(|(earlier_request, response)| {
                request_matches_cached_item(request, earlier_request, response, &options)
            }) {
                return Err(CacheBatchError::InvalidState);
            }
            Self::validate_put(request).map_err(|_| CacheBatchError::Type)?;
        }

        for (request, response) in entries {
            self.put(
                request,
                CachedResponse {
                    response: Box::new(response),
                    opaque_body: None,
                },
            );
        }
        Ok(())
    }

    /// Applies the operation to this list and sends the result back to script.
    fn run(&mut self, operation: CacheOperation) {
        let (callback, response) = match operation {
            CacheOperation::Match {
                mode,
                request,
                options,
                origin,
                client,
                callback,
            } => {
                // <https://w3c.github.io/ServiceWorker/#cache-matchall>
                // Step 5: Run these substeps in parallel:
                let result = self.match_all(mode, request.as_deref(), &options, origin, &client);
                (
                    callback,
                    CacheOperationResponse::MatchResult { mode, result },
                )
            },
            CacheOperation::AddAll { entries, callback } => {
                // <https://w3c.github.io/ServiceWorker/#cache-addAll>
                // Step 7.6.2: Invoke Batch Cache Operations with operations. If this throws an
                // exception, set errorData to the exception.
                let result = self.add_all(entries);
                (callback, CacheOperationResponse::AddAllResult(result))
            },
            CacheOperation::Keys {
                request,
                options,
                callback,
            } => {
                // <https://w3c.github.io/ServiceWorker/#cache-keys>
                // Step 5: Run these substeps in parallel:
                let requests = self.keys(request.as_deref(), &options);
                (callback, CacheOperationResponse::KeysResult(Ok(requests)))
            },
            CacheOperation::Put {
                request,
                response,
                opaque_body,
                callback,
            } => {
                let response = CachedResponse {
                    response,
                    opaque_body,
                };
                // <https://w3c.github.io/ServiceWorker/#cache-put>
                // Step 19.2.2: Invoke Batch Cache Operations with operations. If this throws an
                // exception, set errorData to the exception.
                let result = Self::validate_put(&request).map(|()| self.put(*request, response));
                (callback, CacheOperationResponse::PutResult(result))
            },
            CacheOperation::Delete {
                request,
                options,
                callback,
            } => {
                // <https://w3c.github.io/ServiceWorker/#cache-delete>
                // Step 12.2: Let requestResponses be the result of running Batch Cache Operations
                // with operations. If this throws an exception, set errorData to the exception.
                let deleted = self.remove_matching(&request, &options);
                (callback, CacheOperationResponse::DeleteResult(Ok(deleted)))
            },
        };
        if callback.send(response).is_err() {
            error!("Failed to send Cache operation response to script.");
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct CacheId(u64);

enum CacheEvent {
    Operation(CacheId, Option<CacheOperation>),
    Released(CacheId),
}

impl Drop for CacheEvent {
    /// Reports an error to script if the storage thread stops before the operation runs.
    fn drop(&mut self) {
        let Self::Operation(_, operation) = self else {
            return;
        };
        let Some(operation) = operation.take() else {
            return;
        };
        let message = "The cache storage thread has stopped".to_owned();
        let (callback, response) = match operation {
            CacheOperation::Match { mode, callback, .. } => (
                callback,
                CacheOperationResponse::MatchResult {
                    mode,
                    result: Err(CacheMatchError::Storage(message)),
                },
            ),
            CacheOperation::AddAll { callback, .. } => (
                callback,
                CacheOperationResponse::AddAllResult(Err(CacheBatchError::Internal(message))),
            ),
            CacheOperation::Keys { callback, .. } => {
                (callback, CacheOperationResponse::KeysResult(Err(message)))
            },
            CacheOperation::Put { callback, .. } => {
                (callback, CacheOperationResponse::PutResult(Err(message)))
            },
            CacheOperation::Delete { callback, .. } => {
                (callback, CacheOperationResponse::DeleteResult(Err(message)))
            },
        };
        let _ = callback.send(response);
    }
}

struct CacheReference {
    id: CacheId,
    events: Sender<CacheEvent>,
}

impl CacheReference {
    /// Forwards operations to the storage thread with this cache's ID.
    fn handle(self: &Arc<Self>) -> Result<CacheHandle, CacheStorageError<()>> {
        let handles = Self::handles(vec![Arc::clone(self)])?;
        handles.iter().next().ok_or(CacheStorageError::Internal(()))
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-match>
    fn handles(caches: Vec<Arc<Self>>) -> Result<CacheHandles, CacheStorageError<()>> {
        let count = caches.len();
        let callback = GenericCallback::<(usize, CacheOperation)>::new(move |message| {
            let Ok((index, operation)) = message else {
                return;
            };
            if let Some(cache) = caches.get(index) {
                let _ = cache
                    .events
                    .send(CacheEvent::Operation(cache.id, Some(operation)));
            }
        })
        .map_err(|_| CacheStorageError::Internal(()))?;
        Ok(CacheHandles { count, callback })
    }
}

impl Drop for CacheReference {
    /// Queues cleanup when the name map and all open handles have dropped their references.
    fn drop(&mut self) {
        let _ = self.events.send(CacheEvent::Released(self.id));
    }
}

/// <https://infra.spec.whatwg.org/#string-is>
fn cache_database_name(cache_name: &[u16]) -> String {
    // A string a is or is identical to a string b if it consists of the same sequence of code units.
    const PREFIX: &str = "utf16:";
    if let Ok(name) = String::from_utf16(cache_name) &&
        !name.starts_with(PREFIX)
    {
        return name;
    }

    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut name = String::with_capacity(PREFIX.len() + 4 * cache_name.len());
    name.push_str(PREFIX);
    for &unit in cache_name {
        for shift in [12, 8, 4, 0] {
            name.push(char::from(HEX[usize::from((unit >> shift) & 0xf)]));
        }
    }
    name
}

pub struct MemCacheStorageEngine {
    /// “A name to cache map is an ordered map”
    /// <https://w3c.github.io/ServiceWorker/#dfn-name-to-cache-map>
    caches_by_storage_key: HashMap<StorageKey, IndexMap<CacheName, Arc<CacheReference>>>,
    caches: HashMap<CacheId, RequestResponseList>,
    next_cache_id: u64,
    events: Sender<CacheEvent>,
}

impl CacheStorageEngine for MemCacheStorageEngine {
    type Error = ();

    /// Uses the cache ID so old handles still work after a name is deleted and reused.
    fn handle_event(&mut self, mut event: CacheEvent) {
        match event {
            CacheEvent::Operation(id, ref mut operation) => {
                if let Some(cache) = self.caches.get_mut(&id) {
                    cache.run(operation.take().unwrap());
                }
            },
            CacheEvent::Released(id) => {
                self.caches.remove(&id);
            },
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-match>
    fn caches_for_match(
        &self,
        storage_key: &StorageKey,
        cache_name: Option<&[u16]>,
    ) -> Result<CacheHandles, CacheStorageError<Self::Error>> {
        let Some(caches) = self.caches_by_storage_key.get(storage_key) else {
            return CacheReference::handles(Vec::new());
        };
        let matches = if let Some(name) = cache_name {
            // Step 1.1.1: For each cacheName → cache of the relevant name to cache map:
            // Step 1.1.1.1: If options["cacheName"] matches cacheName, then:
            caches.get(name).into_iter().cloned().collect()
        } else {
            // Step 2.2: For each cacheName → cache of the relevant name to cache map:
            caches.values().cloned().collect()
        };
        CacheReference::handles(matches)
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-has>
    /// The parallel steps.
    fn has_cache(
        &self,
        storage_key: &StorageKey,
        cache_name: &[u16],
    ) -> Result<bool, CacheStorageError<Self::Error>> {
        // Step 2.1:For each key → value of the relevant name to cache map:
        // Step 2.1.1: If cacheName matches key, resolve promise with true and abort these steps.
        // Step 2.2: Resolve promise with false.
        // Note: promise resolved in the callback in CacheStorage.
        Ok(self
            .caches_by_storage_key
            .get(storage_key)
            .is_some_and(|caches| caches.contains_key(cache_name)))
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-open>
    /// The parallel steps.
    fn open_cache(
        &mut self,
        storage_key: StorageKey,
        cache_name: CacheName,
        proxy_map: &StorageProxyMap,
    ) -> Result<CacheHandle, CacheStorageError<Self::Error>> {
        // Step 2.1: For each key → value of the relevant name to cache map:
        // Step 2.1.1: If cacheName matches key, then:
        if let Some(cache) = self
            .caches_by_storage_key
            .get(&storage_key)
            .and_then(|map| map.get(&cache_name))
        {
            // Step 2.1.1.1: Resolve promise with a new Cache object that represents value.
            // Note: promise resolved in script.
            // Step 2.1.1.2: Abort these steps.
            return cache.handle();
        }

        // Step 2.2: Let cache be a new request response list.
        let id = CacheId(self.next_cache_id);
        self.next_cache_id += 1;
        let cache = Arc::new(CacheReference {
            id,
            events: self.events.clone(),
        });
        let handle = cache.handle()?;
        let list = RequestResponseList { list: Vec::new() };

        // Step 2.3: Set the relevant name to cache map[cacheName] to cache.
        // If this cache write operation failed due to exceeding the granted quota limit,
        // reject promise with a QuotaExceededError and abort these steps.
        // Note: there are no quota checks storage side at this point.
        let Ok(response) = proxy_map
            .handle
            .create_database(proxy_map.bottle_id, cache_database_name(&cache_name))
            .recv()
        else {
            return Err(CacheStorageError::Internal(()));
        };
        if response.is_err() {
            return Err(CacheStorageError::Internal(()));
        }
        self.caches.insert(id, list);
        self.caches_by_storage_key
            .entry(storage_key)
            .or_default()
            .insert(cache_name, cache);

        // Step 2.4: Resolve promise with a new Cache object that represents cache.
        // Note: promise resolved in script.
        Ok(handle)
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-keys>
    fn cache_names(&self, storage_key: &StorageKey) -> Vec<CacheName> {
        // Step 2.1: Let cacheKeys be the result of getting the keys of the relevant name to cache map.
        // Note: The items in the result ordered set are in the order that their corresponding entry
        // was added to the name to cache map.
        self.caches_by_storage_key
            .get(storage_key)
            .map(|caches| caches.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-cachestorage-delete>
    /// The "running the algorithm specified in has" part, and the parallel steps.
    fn delete_cache(
        &mut self,
        storage_key: &StorageKey,
        cache_name: &[u16],
        proxy: &StorageProxyMap,
    ) -> Result<bool, CacheStorageError<Self::Error>> {
        // Step 1: Let promise be the result of running the algorithm specified in has(cacheName) method with cacheName.
        // Step 2: Return the result of reacting to promise with a fulfillment handler that,
        // when called with argument cacheExists,
        // performs the following substeps:
        // Note: skipping th promise here.

        // Step 2.1: If cacheExists is false, then:
        // Step 2.1.1: Return false.
        let Some(caches) = self.caches_by_storage_key.get_mut(storage_key) else {
            return Ok(false);
        };

        // Step 2.3: Run the following substeps in parallel:
        // Step 2.3.1: Remove the relevant name to cache map[cacheName].
        let has = caches.shift_remove(cache_name).is_some();
        if caches.is_empty() {
            self.caches_by_storage_key.remove(storage_key);
        }

        if has {
            let Ok(response) = proxy
                .handle
                .delete_database(proxy.bottle_id, cache_database_name(cache_name))
                .recv()
            else {
                return Err(CacheStorageError::Internal(()));
            };
            if response.is_err() {
                return Err(CacheStorageError::Internal(()));
            }
        }

        // Step 2.3.2: Resolve cacheJobPromise with true.
        // Note: promise resolved in script.
        Ok(has)
    }
}

pub trait CacheStorageThreadFactory {
    fn new() -> Self;
}

impl CacheStorageThreadFactory for CacheStorageThreadHandle {
    /// <https://html.spec.whatwg.org/multipage/#starting-a-new-parallel-queue>
    fn new() -> CacheStorageThreadHandle {
        // Current memory-only implementation needs no tempdir or config dir.
        let (generic_sender, generic_receiver) = generic_channel::channel().unwrap();
        let sender_clone = generic_sender.clone();
        // Step 1: Let parallelQueue be a new parallel queue.
        let (events_sender, events_receiver) = unbounded();
        // Step 2: Run the following steps in parallel:
        thread::Builder::new()
            .name("CacheStorageThread".to_owned())
            .spawn(move || {
                let engine = MemCacheStorageEngine {
                    caches_by_storage_key: Default::default(),
                    caches: HashMap::new(),
                    next_cache_id: 0,
                    events: events_sender,
                };
                let mut cache_storage_thread = CacheStorageThread::new(
                    sender_clone,
                    generic_receiver,
                    events_receiver,
                    engine,
                );
                cache_storage_thread.start();
            })
            .expect("Thread spawning failed");

        CacheStorageThreadHandle::new(generic_sender)
    }
}

struct CacheStorageThread<E: CacheStorageEngine> {
    receiver: RoutedReceiver<CacheStorageThreadMessage>,
    events: Receiver<CacheEvent>,
    // Note: a sender to self might be required later for the storage engine.
    _sender: GenericSender<CacheStorageThreadMessage>,
    engine: E,
}

impl<E> CacheStorageThread<E>
where
    E: CacheStorageEngine,
{
    /// <https://html.spec.whatwg.org/multipage/#parallel-queue>
    pub fn new(
        _sender: GenericSender<CacheStorageThreadMessage>,
        receiver: GenericReceiver<CacheStorageThreadMessage>,
        events: Receiver<CacheEvent>,
        engine: E,
    ) -> CacheStorageThread<E> {
        CacheStorageThread {
            _sender,
            receiver: receiver.route_preserving_errors(),
            events,
            engine,
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#starting-a-new-parallel-queue>
    pub fn start(&mut self) {
        // Step 2.1: While true:
        loop {
            let message = select! {
                recv(self.receiver) -> message => match message {
                    Ok(Ok(message)) => message,
                    _ => return,
                },
                recv(self.events) -> event => {
                    let Ok(event) = event else { return };
                    // Step 2.1.2: If steps is not nothing, then run steps.
                    self.engine.handle_event(event);
                    continue;
                },
            };
            match message {
                CacheStorageThreadMessage::CachesForMatch {
                    storage_key,
                    cache_name,
                    callback,
                } => {
                    let result = self
                        .engine
                        .caches_for_match(&storage_key, cache_name.as_deref());
                    if callback
                        .send(result.map_err(|error| format!("{error:?}")))
                        .is_err()
                    {
                        error!("Failed to send response to script for CachesForMatch message.");
                    }
                },
                CacheStorageThreadMessage::HasCache {
                    storage_key,
                    cache_name,
                    proxy: _,
                    callback,
                } => {
                    // <https://w3c.github.io/ServiceWorker/#cache-storage-has>
                    // Step 2: Run the following substeps in parallel:
                    let result = self.engine.has_cache(&storage_key, &cache_name);
                    if callback
                        .send(CacheStorageThreadResponse::HasCacheResult(
                            result.map_err(|e| format!("{:?}", e)),
                        ))
                        .is_err()
                    {
                        error!("Failed to send response to script for HasCache message.");
                    }
                },
                CacheStorageThreadMessage::OpenCache {
                    storage_key,
                    cache_name,
                    proxy,
                    callback,
                } => {
                    // <https://w3c.github.io/ServiceWorker/#cache-storage-open>
                    // Step 2: Run the following substeps in parallel:
                    let result = self.engine.open_cache(storage_key, cache_name, &proxy);
                    if callback
                        .send(CacheStorageThreadResponse::OpenCacheResult(
                            result.map_err(|e| format!("{:?}", e)),
                        ))
                        .is_err()
                    {
                        error!("Failed to send response to script for OpenCache message.");
                    }
                },
                CacheStorageThreadMessage::CacheNames {
                    storage_key,
                    callback,
                } => {
                    // <https://w3c.github.io/ServiceWorker/#cache-storage-keys>
                    // Step 2: Run the following substeps in parallel:
                    let names = self.engine.cache_names(&storage_key);
                    if callback
                        .send(CacheStorageThreadResponse::CacheNames(names))
                        .is_err()
                    {
                        error!("Failed to send response to script for CacheNames message.");
                    }
                },
                CacheStorageThreadMessage::DeleteCache {
                    storage_key,
                    cache_name,
                    proxy,
                    callback,
                } => {
                    // <https://w3c.github.io/ServiceWorker/#cache-storage-delete>
                    // Step 2.3: Run the following substeps in parallel:
                    let result = self.engine.delete_cache(&storage_key, &cache_name, &proxy);
                    if callback
                        .send(CacheStorageThreadResponse::DeleteCacheResult(
                            result.map_err(|e| format!("{:?}", e)),
                        ))
                        .is_err()
                    {
                        error!("Failed to send response to script for DeleteCache message.");
                    }
                },
                CacheStorageThreadMessage::Exit(sender) => {
                    let _ = sender.send(());
                    break;
                },
            }
        }
    }
}
