/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::path::PathBuf;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::header::CACHE_CONTROL;
use http::{HeaderValue, Method, StatusCode};
use http_body_util::combinators::BoxBody;
use hyper::body::Incoming;
use hyper::{Request as HyperRequest, Response as HyperResponse};
use net::async_runtime::{self, spawn_blocking_task};
use net::test_util::{make_body, make_server};
use net_traits::request::{CacheMode, Referrer, RequestBuilder};
use servo_base::id::TEST_PIPELINE_ID;
use servo_config::opts::Opts;
use servo_config::prefs::Preferences;

use crate::{fetch_with_context, new_fetch_context_with_cache};

#[test]
fn simple_disk_restore() {
    let _runtime = async_runtime::init_async_runtime();
    let disk_cache_folder = tempfile::tempdir().unwrap();
    let disk_cache_path = disk_cache_folder.path().to_owned();

    let disk_cache_path = disk_cache_path.as_os_str().to_string_lossy().into_owned();

    servo_config::prefs::set(Preferences {
        network_http_cache_size: 1,
        network_http_disk_cache_enabled: true,
        ..Default::default()
    });

    servo_config::opts::initialize_options(Opts {
        cache_directory: Some(disk_cache_folder.path().to_owned()),
        ..Default::default()
    });

    let mut fetch_context =
        new_fetch_context_with_cache(None, None, None, Some(PathBuf::from(disk_cache_path)));
    {
        let cache = &fetch_context.state.http_cache;
        let disk_cache = cache.disk_cache();
        assert!(disk_cache.is_some());
        let disk_cache = disk_cache.unwrap();
        assert!(disk_cache.keys_in_database().is_empty());
    }

    // Put 4 elements in the cache
    for _i in 0..4 {
        let handler =
            move |_request: HyperRequest<Incoming>,
                  response: &mut HyperResponse<BoxBody<Bytes, hyper::Error>>| {
                response
                    .headers_mut()
                    .insert(CACHE_CONTROL, HeaderValue::from_static("max-age=36000"));
                *response.body_mut() = make_body(vec![1, 2, 3]);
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
    }

    let memory_cache = &fetch_context.state.http_cache;
    let (sender, receiver) = crossbeam_channel::unbounded();
    // Preventing race as sending to disk cache is lazy
    spawn_blocking_task(async move {
        loop {
            if memory_cache.len() == 1 {
                break;
            }
        }
        let _ = sender.send(());
    });

    let _ = receiver.recv_deadline(Instant::now() + Duration::from_secs(2));

    let disk_cache = memory_cache.disk_cache();
    assert!(disk_cache.is_some());
    let disk_cache = disk_cache.unwrap();

    let values_in_database = disk_cache.keys_in_database();
    let value1 = values_in_database[0].clone();
    let value2 = values_in_database[1].clone();

    let (sender1, receiver1) = crossbeam_channel::unbounded();
    let (sender2, receiver2) = crossbeam_channel::unbounded();

    spawn_blocking_task(async move {
        let mut value = memory_cache.get_or_guard(value1).await;
        assert!(
            value.try_as_mut().is_some(),
            "Could not restore value that was send to disk"
        );
        assert!(sender1.send(()).is_ok());
    });

    spawn_blocking_task(async move {
        let mut value = memory_cache.get_or_guard(value2).await;
        assert!(
            value.try_as_mut().is_some(),
            "Could not restore value that was send to disk"
        );
        assert!(sender2.send(()).is_ok());
    });

    let _ = receiver1.recv_deadline(Instant::now() + Duration::from_secs(2));
    let _ = receiver2.recv_deadline(Instant::now() + Duration::from_secs(2));
}
