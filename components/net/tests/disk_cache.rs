/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use crossbeam_channel::Sender;
use http::header::{CACHE_CONTROL, CONTENT_ENCODING};
use http::{HeaderValue, Method, StatusCode};
use http_body_util::combinators::BoxBody;
use hyper::body::Incoming;
use hyper::{Request as HyperRequest, Response as HyperResponse};
use net::async_runtime::{self, spawn_blocking_task, spawn_task};
use net::http_cache::CacheKey;
use net::test_util::{make_body, make_server};
use net_traits::request::{CacheMode, Referrer, RequestBuilder};
use net_traits::response::ResponseBody;
use parking_lot::Mutex;
use servo_base::id::TEST_PIPELINE_ID;
use servo_config::prefs::Preferences;

use crate::{fetch_with_context, new_fetch_context_with_cache};

#[test]
fn simple_disk_restore() {
    let _runtime = async_runtime::init_async_runtime();
    let disk_cache_folder = tempfile::tempdir().unwrap();
    let disk_cache_path = disk_cache_folder.path().to_owned();

    servo_config::prefs::set(Preferences {
        network_http_cache_size: 1,
        network_http_disk_cache_enabled: true,
        ..Default::default()
    });

    let mut fetch_context = new_fetch_context_with_cache(None, None, None, Some(disk_cache_path));
    {
        let cache = &fetch_context.state.http_cache;
        let disk_cache = cache.disk_cache();
        assert!(disk_cache.is_some());
        let disk_cache = disk_cache.unwrap();
        assert!(disk_cache.keys_in_database().is_empty());
    }

    let mut key_to_bytes: HashMap<CacheKey, Vec<u8>> = HashMap::new();

    // Put 4 elements in the cache. As the memory size is 1, 3 should be evicted.
    for _i in 0..4 {
        let mut bytes = [0u8; 10];
        rand::fill(&mut bytes);
        let handler =
            move |_request: HyperRequest<Incoming>,
                  response: &mut HyperResponse<BoxBody<Bytes, hyper::Error>>| {
                response
                    .headers_mut()
                    .insert(CACHE_CONTROL, HeaderValue::from_static("max-age=36000"));
                *response.body_mut() = make_body(bytes.to_vec());
                *response.status_mut() = StatusCode::OK;
            };
        let (server, url) = make_server(handler);

        let request = RequestBuilder::new(None, url.clone(), Referrer::NoReferrer)
            .method(Method::GET)
            .cache_mode(CacheMode::ForceCache)
            .origin(url.origin())
            .pipeline_id(Some(TEST_PIPELINE_ID))
            .policy_container(Default::default())
            .build();

        key_to_bytes.insert(CacheKey::from(url.url()), bytes.to_vec());

        let _response = fetch_with_context(request, &mut fetch_context);
        server.close();
    }

    let disk_cache = fetch_context.state.http_cache.disk_cache();
    assert!(disk_cache.is_some());
    let disk_cache = disk_cache.unwrap();
    let disk_cache_clone = disk_cache.clone();

    // Preventing race as sending to disk cache is lazy
    let now = Instant::now();
    while Instant::now() < now + Duration::from_secs(3) {
        if disk_cache_clone.keys_in_database().len() == 3 {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    let values_in_database = disk_cache.keys_in_database();
    assert_eq!(values_in_database.len(), 3);
    let value1 = values_in_database[0].clone();
    let value2 = values_in_database[1].clone();

    let (sender1, receiver1) = crossbeam_channel::unbounded();
    let (sender2, receiver2) = crossbeam_channel::unbounded();

    let key_to_bytes = Arc::new(Mutex::new(key_to_bytes));

    let state = fetch_context.state.clone();
    let key_to_bytes_clone = key_to_bytes.clone();
    spawn_task(async move {
        let bytes = key_to_bytes_clone.lock().get(&value1).unwrap().to_owned();
        let mut value = state.http_cache.get_or_guard(value1).await;
        assert!(
            value.try_as_mut().is_some(),
            "Could not restore value that was sent to disk"
        );
        assert_eq!(
            *value.try_as_mut().unwrap().first().unwrap().body().lock(),
            ResponseBody::Done(bytes)
        );
        assert!(sender1.send(()).is_ok());
    });

    let state = fetch_context.state.clone();
    let key_to_bytes_clone = key_to_bytes.clone();
    spawn_task(async move {
        let bytes = key_to_bytes_clone.lock().get(&value2).unwrap().to_owned();
        let mut value = state.http_cache.get_or_guard(value2).await;
        assert!(
            value.try_as_mut().is_some(),
            "Could not restore value that was sent to disk"
        );
        assert_eq!(
            *value.try_as_mut().unwrap().first().unwrap().body().lock(),
            ResponseBody::Done(bytes)
        );
        assert!(sender2.send(()).is_ok());
    });

    receiver1
        .recv_deadline(Instant::now() + Duration::from_secs(2))
        .expect("Timeout");
    receiver2
        .recv_deadline(Instant::now() + Duration::from_secs(2))
        .expect("Timeout");
}

fn find_current_serialized_cache_size(body_size: usize, sender: Sender<usize>) {
    servo_config::prefs::set(Preferences {
        network_http_cache_size: 1,
        ..Default::default()
    });

    let mut fetch_context = new_fetch_context_with_cache(None, None, None, None);
    let mut bytes = vec![0u8; body_size];
    rand::fill(&mut bytes);
    let handler =
        move |_request: HyperRequest<Incoming>,
              response: &mut HyperResponse<BoxBody<Bytes, hyper::Error>>| {
            response
                .headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("max-age=36000"));
            *response.body_mut() = make_body(bytes.to_vec());
            *response.status_mut() = StatusCode::OK;
        };
    let (server, url) = make_server(handler);

    let request = RequestBuilder::new(None, url.clone(), Referrer::NoReferrer)
        .method(Method::GET)
        .cache_mode(CacheMode::ForceCache)
        .origin(url.origin())
        .pipeline_id(Some(TEST_PIPELINE_ID))
        .policy_container(Default::default())
        .build();

    let _response = fetch_with_context(request, &mut fetch_context);
    server.close();
    let state = fetch_context.state.clone();
    spawn_task(async move {
        let mut guard = state
            .http_cache
            .get_or_guard(CacheKey::from(url.url()))
            .await;
        let response = guard.try_as_mut().unwrap();
        let length = postcard::to_stdvec(response).unwrap().len();
        assert!(sender.send(length).is_ok());
    });
}

#[test]
fn disk_cache_evict_oldest_entry_first() {
    const BODY_SIZE: usize = 1000;
    let _runtime = async_runtime::init_async_runtime();
    let disk_cache_folder = tempfile::tempdir().unwrap();
    let disk_cache_path = disk_cache_folder.path().to_owned();

    let (sender, receiver) = crossbeam_channel::unbounded();

    find_current_serialized_cache_size(BODY_SIZE, sender);

    let serialized_size = receiver
        .recv_deadline(Instant::now() + Duration::from_secs(2))
        .expect("Deadline reached");

    servo_config::prefs::set(Preferences {
        network_http_cache_size: 1,
        network_http_disk_cache_enabled: true,
        network_http_disk_cache_size: ((serialized_size as f64) * 1.5).round() as u64,
        ..Default::default()
    });

    let mut fetch_context = new_fetch_context_with_cache(None, None, None, Some(disk_cache_path));
    {
        let cache = &fetch_context.state.http_cache;
        let disk_cache = cache.disk_cache();
        assert!(disk_cache.is_some());
        let disk_cache = disk_cache.unwrap();
        assert!(disk_cache.keys_in_database().is_empty());
    }

    let mut key_to_bytes: HashMap<CacheKey, Vec<u8>> = HashMap::new();
    let mut keys_in_order = vec![];

    // Put 4 elements in the cache. As the memory size is 1, 3 should be evicted.
    for _i in 0..4 {
        let mut bytes = vec![0u8; BODY_SIZE];
        rand::fill(&mut bytes);
        let bytes_clone = bytes.clone();
        let handler =
            move |_request: HyperRequest<Incoming>,
                  response: &mut HyperResponse<BoxBody<Bytes, hyper::Error>>| {
                response
                    .headers_mut()
                    .insert(CACHE_CONTROL, HeaderValue::from_static("max-age=36000"));
                *response.body_mut() = make_body(bytes.clone());
                *response.status_mut() = StatusCode::OK;
            };
        let (server, url) = make_server(handler);

        let request = RequestBuilder::new(None, url.clone(), Referrer::NoReferrer)
            .method(Method::GET)
            .cache_mode(CacheMode::ForceCache)
            .origin(url.origin())
            .pipeline_id(Some(TEST_PIPELINE_ID))
            .policy_container(Default::default())
            .build();

        key_to_bytes.insert(CacheKey::from(url.url()), bytes_clone);
        keys_in_order.push(CacheKey::from(url.url()));

        let _response = fetch_with_context(request, &mut fetch_context);
        server.close();
        // Disk Cache has a granularity of seconds.
        std::thread::sleep(Duration::from_secs(1) + Duration::from_millis(1));
    }

    let disk_cache = fetch_context.state.http_cache.disk_cache();
    assert!(disk_cache.is_some());
    let disk_cache = disk_cache.unwrap();
    let disk_cache_clone = disk_cache.clone();

    // Preventing race as sending to disk cache is lazy
    let now = Instant::now();
    while Instant::now() < now + Duration::from_secs(3) {
        if disk_cache_clone.keys_in_database() == vec![keys_in_order.get(3).unwrap().clone()] {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    let values_in_database = disk_cache.keys_in_database();

    // element 1 stays in the disk cache and element 4 is the last in the database.
    let value1 = values_in_database[0].clone();

    assert_eq!(&value1, keys_in_order.get(3).unwrap());

    let (sender1, receiver1) = crossbeam_channel::unbounded();

    let key_to_bytes = Arc::new(Mutex::new(key_to_bytes));

    let state = fetch_context.state.clone();
    let key_to_bytes_clone = key_to_bytes.clone();
    spawn_task(async move {
        // We need to check first the size as otherwise people might be confused why the test failed.
        // Then we check the key order and then we check the restoration.
        // The order is important as the restoration changes the key order.

        let bytes = key_to_bytes_clone.lock().get(&value1).unwrap().to_owned();
        let mut value = state.http_cache.get_or_guard(value1).await;

        assert!(
            value.try_as_mut().is_some(),
            "Could not restore value that was sent to disk"
        );
        assert_eq!(
            *value.try_as_mut().unwrap().first().unwrap().body().lock(),
            ResponseBody::Done(bytes)
        );

        assert!(sender1.send(()).is_ok());
    });

    receiver1
        .recv_deadline(Instant::now() + Duration::from_secs(2))
        .expect("Timeout");
}

#[test]
fn test_reconstructing_gzip_response() {
    let _runtime = async_runtime::init_async_runtime();
    let disk_cache_folder = tempfile::tempdir().unwrap();
    let disk_cache_path = disk_cache_folder.path().to_owned();

    servo_config::prefs::set(Preferences {
        network_http_cache_size: 1,
        network_http_disk_cache_enabled: true,
        ..Default::default()
    });

    #[derive(Clone, Debug, Hash)]
    struct Response {
        compressed: Vec<u8>,
        uncompressed: Vec<u8>,
    }

    let mut responses = Vec::new();
    for _i in 0..3 {
        let mut uncompressed = [0u8; 10];
        rand::fill(&mut uncompressed);
        let uncompressed = uncompressed.to_vec();
        let mut gzip_encoder =
            flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());

        assert!(gzip_encoder.write_all(&uncompressed).is_ok());
        let compressed = gzip_encoder.finish().unwrap();

        responses.push(Response {
            uncompressed,
            compressed,
        });
    }

    let mut fetch_context = new_fetch_context_with_cache(None, None, None, Some(disk_cache_path));
    {
        let cache = &fetch_context.state.http_cache;
        let disk_cache = cache.disk_cache();
        assert!(disk_cache.is_some());
        let disk_cache = disk_cache.unwrap();
        assert!(disk_cache.values_in_database().is_empty());
    }

    let url_to_response_map: Arc<Mutex<HashMap<CacheKey, Response>>> =
        Arc::new(Mutex::new(HashMap::new()));

    // One element will stay in the memory cache.
    for _i in 0..3 {
        let url_to_response_map = url_to_response_map.clone();
        let constructed_response = responses.pop().unwrap();
        let compressed = constructed_response.compressed.clone();

        let handler =
            move |_request: HyperRequest<Incoming>,
                  response: &mut HyperResponse<BoxBody<Bytes, hyper::Error>>| {
                response
                    .headers_mut()
                    .insert(CACHE_CONTROL, HeaderValue::from_static("max-age=36000"));
                response
                    .headers_mut()
                    .insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
                *response.body_mut() = make_body(compressed.clone());
                *response.status_mut() = StatusCode::OK;
            };
        let (server, url) = make_server(handler);
        url_to_response_map
            .lock()
            .insert(CacheKey::from(url.url()), constructed_response.clone());

        let request = RequestBuilder::new(None, url.clone(), Referrer::NoReferrer)
            .method(Method::GET)
            .cache_mode(CacheMode::ForceCache)
            .origin(url.origin())
            .pipeline_id(Some(TEST_PIPELINE_ID))
            .policy_container(Default::default())
            .build();

        let _response = fetch_with_context(request, &mut fetch_context);
        server.close();
    }

    assert!(fetch_context.state.http_cache.disk_cache().is_some());

    // Preventing race as sending to disk cache is lazy
    let now = Instant::now();
    let disk_cache_clone = fetch_context.state.http_cache.disk_cache().unwrap();
    while Instant::now() < now + Duration::from_secs(3) {
        if disk_cache_clone.keys_in_database().len() == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        fetch_context
            .state
            .http_cache
            .disk_cache()
            .unwrap()
            .keys_in_database()
            .len(),
        2
    );

    let disk_cache = fetch_context.state.http_cache.disk_cache().unwrap();
    let values_in_database = disk_cache.values_in_database();
    let value1 = values_in_database[0].key.clone();
    let value2 = values_in_database[1].key.clone();

    let (sender1, receiver1) = crossbeam_channel::unbounded();
    let (sender2, receiver2) = crossbeam_channel::unbounded();

    let state = fetch_context.state.clone();
    let url_to_response_map_clone = url_to_response_map.clone();
    spawn_blocking_task(async move {
        let mut value = state.http_cache.get_or_guard(value1.clone()).await;
        assert!(value.try_as_mut().is_some());
        let cached_resource = &value.try_as_mut().unwrap()[0];
        let body_for_testing = cached_resource.body();
        let body = body_for_testing.lock();

        let uncompressed = url_to_response_map_clone
            .lock()
            .get(&value1)
            .unwrap()
            .uncompressed
            .clone();
        assert_eq!(*body, ResponseBody::Done(uncompressed));

        assert!(sender1.send(()).is_ok());
    });

    let state = fetch_context.state.clone();
    let url_to_response_map_clone = url_to_response_map.clone();
    spawn_blocking_task(async move {
        let mut value = state.http_cache.get_or_guard(value2.clone()).await;
        assert!(value.try_as_mut().is_some());
        let cached_resource = &value.try_as_mut().unwrap()[0];
        let body_for_testing = cached_resource.body();
        let body = body_for_testing.lock();

        let uncompressed = url_to_response_map_clone
            .lock()
            .get(&value2)
            .unwrap()
            .uncompressed
            .clone();
        assert_eq!(*body, ResponseBody::Done(uncompressed));
        assert!(sender2.send(()).is_ok());
    });

    receiver1
        .recv_deadline(Instant::now() + Duration::from_secs(5))
        .expect("Deadline");
    receiver2
        .recv_deadline(Instant::now() + Duration::from_secs(5))
        .expect("Deadlien");
}
