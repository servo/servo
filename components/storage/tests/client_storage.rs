/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::mpsc;
use std::time::Duration;

use rusqlite::Connection;
use servo_base::generic_channel;
use servo_base::generic_channel::GenericCallback;
use servo_base::id::{
    BrowsingContextId, PIPELINE_NAMESPACE, PipelineNamespace, PipelineNamespaceId, WebViewId,
};
use servo_url::{ImmutableOrigin, ServoUrl};
use storage::{ClientStorageThreadFactory, DataDirectory};
use storage_traits::client_storage::connection::{
    ClientStorageConnection, Request, Response, StorageManagerRequest, StorageManagerResponse,
    ToClient,
};
use storage_traits::client_storage::{
    ClientStorageThreadHandle, ClientStorageThreadMessage, StorageIdentifier, StorageKey,
    StorageProxyMap, StorageType,
};

fn install_test_namespace() {
    if PIPELINE_NAMESPACE.get().is_none() {
        PipelineNamespace::install(PipelineNamespaceId(1));
    }
}

fn open_registry(storage_directory: &DataDirectory) -> Connection {
    Connection::open(
        storage_directory
            .subdirectory("client-storage-v1")
            .join("reg.sqlite"),
    )
    .expect("Registry database should exist")
}

fn obtain_bottle_map(
    handle: &ClientStorageThreadHandle,
    storage_type: StorageType,
    webview: Option<WebViewId>,
    storage_identifier: StorageIdentifier,
    origin: servo_url::ImmutableOrigin,
) -> StorageProxyMap {
    handle
        .obtain_a_storage_bottle_map(storage_type, webview, storage_identifier, origin)
        .recv()
        .unwrap()
        .unwrap()
}

#[test]
fn test_exit() {
    let storage_directory = DataDirectory::temporary_with_fallback(None);
    let handle: ClientStorageThreadHandle = ClientStorageThreadFactory::new(&storage_directory);

    let (sender, receiver) = generic_channel::channel().unwrap();
    handle
        .send(ClientStorageThreadMessage::Exit(sender))
        .unwrap();
    receiver.recv().unwrap();

    // Workaround for https://github.com/servo/servo/issues/32912
    #[cfg(windows)]
    std::thread::sleep(std::time::Duration::from_millis(1000));
}

#[test]
fn test_workflow() {
    install_test_namespace();
    let storage_directory = DataDirectory::temporary_with_fallback(None);
    let handle: ClientStorageThreadHandle = ClientStorageThreadFactory::new(&storage_directory);

    let url = ServoUrl::parse("https://example.com").unwrap();

    // Obtain a first storage proxy map.
    let storage_proxy_map = handle
        .obtain_a_storage_bottle_map(
            StorageType::Local,
            Some(WebViewId::new(servo_base::id::TEST_PAINTER_ID)),
            StorageIdentifier::IndexedDB,
            url.origin(),
        )
        .recv()
        .unwrap()
        .unwrap();

    // Create a db.
    let receiver = handle.create_database(storage_proxy_map.bottle_id, "test1".to_string());
    let (path, created) = receiver.recv().unwrap().expect("Path should be created");
    assert!(created);

    assert!(std::fs::read_dir(path.clone()).is_ok());

    // Create another db with the same name.
    let receiver = handle.create_database(storage_proxy_map.bottle_id, "test1".to_string());
    let (path, created) = receiver.recv().unwrap().expect("Path should be created");
    assert!(!created);

    // Create another db with a different same.
    let receiver = handle.create_database(storage_proxy_map.bottle_id, "test2".to_string());
    let (yet_another_path, created) = receiver.recv().unwrap().expect("Path should be created");
    assert_ne!(path, yet_another_path);
    assert!(created);

    // Delete the dbs.
    let receiver = handle.delete_database(storage_proxy_map.bottle_id, "test1".to_string());
    receiver.recv().unwrap().expect("Db should be deleted");
    let receiver = handle.delete_database(storage_proxy_map.bottle_id, "test2".to_string());
    receiver.recv().unwrap().expect("Db should be deleted");

    assert!(std::fs::read_dir(path).is_err());

    // Get another proxy map fro the same parameters.
    let second_proxy_map = handle
        .obtain_a_storage_bottle_map(
            StorageType::Local,
            Some(WebViewId::new(servo_base::id::TEST_PAINTER_ID)),
            StorageIdentifier::IndexedDB,
            url.origin(),
        )
        .recv()
        .unwrap()
        .unwrap();

    // Bottle id should be the same, because the manager returned the existing id.
    assert_eq!(second_proxy_map.bottle_id, storage_proxy_map.bottle_id);

    // Workaround for https://github.com/servo/servo/issues/32912
    #[cfg(windows)]
    std::thread::sleep(std::time::Duration::from_millis(1000));
}

#[test]
fn test_repeated_local_obtain_reuses_same_logical_rows() {
    install_test_namespace();
    let storage_directory = DataDirectory::temporary_with_fallback(None);
    let handle: ClientStorageThreadHandle = ClientStorageThreadFactory::new(&storage_directory);

    let origin = ServoUrl::parse("https://example.com").unwrap().origin();
    let webview = Some(WebViewId::new(servo_base::id::TEST_PAINTER_ID));

    let first = obtain_bottle_map(
        &handle,
        StorageType::Local,
        webview,
        StorageIdentifier::IndexedDB,
        origin.clone(),
    );
    let second = obtain_bottle_map(
        &handle,
        StorageType::Local,
        webview,
        StorageIdentifier::IndexedDB,
        origin.clone(),
    );

    assert_eq!(first.bottle_id, second.bottle_id);

    let registry = open_registry(&storage_directory);
    let local_shed_count: i64 = registry
        .query_row(
            "SELECT COUNT(*) FROM sheds WHERE storage_type = 'local' AND browsing_context IS NULL;",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let shelf_count: i64 = registry
        .query_row(
            "SELECT COUNT(*) FROM shelves WHERE origin = ?1;",
            [origin.ascii_serialization().into_owned()],
            |row| row.get(0),
        )
        .unwrap();
    let bucket_count: i64 = registry
        .query_row("SELECT COUNT(*) FROM buckets;", [], |row| row.get(0))
        .unwrap();
    let bottle_count: i64 = registry
        .query_row("SELECT COUNT(*) FROM bottles;", [], |row| row.get(0))
        .unwrap();

    assert_eq!(local_shed_count, 1);
    assert_eq!(shelf_count, 1);
    assert_eq!(bucket_count, 1);
    assert_eq!(bottle_count, 4);
}

#[test]
fn test_repeated_session_obtain_reuses_same_logical_rows() {
    install_test_namespace();
    let storage_directory = DataDirectory::temporary_with_fallback(None);
    let handle: ClientStorageThreadHandle = ClientStorageThreadFactory::new(&storage_directory);

    let origin = ServoUrl::parse("https://example.com").unwrap().origin();
    let webview = Some(WebViewId::new(servo_base::id::TEST_PAINTER_ID));
    let browsing_context = Into::<BrowsingContextId>::into(webview.clone().unwrap()).to_string();

    let first = obtain_bottle_map(
        &handle,
        StorageType::Session,
        webview,
        StorageIdentifier::SessionStorage,
        origin.clone(),
    );
    let second = obtain_bottle_map(
        &handle,
        StorageType::Session,
        webview,
        StorageIdentifier::SessionStorage,
        origin.clone(),
    );

    assert_eq!(first.bottle_id, second.bottle_id);

    let registry = open_registry(&storage_directory);
    let session_shed_count: i64 = registry
        .query_row(
            "SELECT COUNT(*) FROM sheds WHERE storage_type = 'session' AND browsing_context = ?1;",
            [browsing_context],
            |row| row.get(0),
        )
        .unwrap();
    let shelf_count: i64 = registry
        .query_row(
            "SELECT COUNT(*) FROM shelves WHERE origin = ?1;",
            [origin.ascii_serialization().into_owned()],
            |row| row.get(0),
        )
        .unwrap();
    let bucket_count: i64 = registry
        .query_row("SELECT COUNT(*) FROM buckets;", [], |row| row.get(0))
        .unwrap();
    let bottle_count: i64 = registry
        .query_row("SELECT COUNT(*) FROM bottles;", [], |row| row.get(0))
        .unwrap();

    assert_eq!(session_shed_count, 1);
    assert_eq!(shelf_count, 1);
    assert_eq!(bucket_count, 1);
    assert_eq!(bottle_count, 1);
}

#[test]
fn test_local_persistence_and_estimate() {
    install_test_namespace();
    let storage_directory = DataDirectory::temporary_with_fallback(None);
    let handle: ClientStorageThreadHandle = ClientStorageThreadFactory::new(&storage_directory);

    let origin = ServoUrl::parse("https://example.com").unwrap().origin();
    let webview = WebViewId::new(servo_base::id::TEST_PAINTER_ID);
    let storage_proxy_map = obtain_bottle_map(
        &handle,
        StorageType::Local,
        Some(webview),
        StorageIdentifier::IndexedDB,
        origin.clone(),
    );

    let (cb, rx) = GenericCallback::new_blocking().unwrap();
    handle.persisted(origin.clone(), cb).unwrap();
    assert!(!rx.recv().unwrap().unwrap());

    let (cb, rx) = GenericCallback::new_blocking().unwrap();
    handle.persist(origin.clone(), false, cb).unwrap();
    assert!(!rx.recv().unwrap().unwrap());

    let (cb, rx) = GenericCallback::new_blocking().unwrap();
    handle.persisted(origin.clone(), cb).unwrap();
    assert!(!rx.recv().unwrap().unwrap());

    let (cb, rx) = GenericCallback::new_blocking().unwrap();
    handle.persist(origin.clone(), true, cb).unwrap();
    assert!(rx.recv().unwrap().unwrap());

    let (cb, rx) = GenericCallback::new_blocking().unwrap();
    handle.persisted(origin.clone(), cb).unwrap();
    assert!(rx.recv().unwrap().unwrap());

    let (path, _created) = handle
        .create_database(storage_proxy_map.bottle_id, "estimate".to_string())
        .recv()
        .unwrap()
        .unwrap();
    let payload = vec![0x5a; 8192];
    std::fs::write(path.join("payload.bin"), &payload).unwrap();

    let (cb, rx) = GenericCallback::new_blocking().unwrap();
    handle.estimate(origin, cb).unwrap();
    let (usage, quota) = rx.recv().unwrap().unwrap();
    assert!(usage >= payload.len() as u64);
    assert!(quota > usage);
}

#[test]
fn test_storage_manager_operations_fail_for_opaque_origins() {
    install_test_namespace();
    let storage_directory = DataDirectory::temporary_with_fallback(None);
    let handle: ClientStorageThreadHandle = ClientStorageThreadFactory::new(&storage_directory);

    let origin = ServoUrl::parse("data:text/plain,hello").unwrap().origin();

    let (cb, rx) = GenericCallback::new_blocking().unwrap();
    handle.persisted(origin.clone(), cb).unwrap();
    assert!(rx.recv().unwrap().is_err());

    let (cb, rx) = GenericCallback::new_blocking().unwrap();
    handle.persist(origin.clone(), true, cb).unwrap();
    assert!(rx.recv().unwrap().is_err());

    let (cb, rx) = GenericCallback::new_blocking().unwrap();
    handle.estimate(origin, cb).unwrap();
    assert!(rx.recv().unwrap().is_err());
}

fn start_thread(storage_directory: &DataDirectory) -> ClientStorageThreadHandle {
    <ClientStorageThreadHandle as ClientStorageThreadFactory>::new(storage_directory)
}

/// Opens a connection the way the constellation does once it approved the
/// storage key.
fn connect(handle: &ClientStorageThreadHandle, origin: ImmutableOrigin) -> ClientStorageConnection {
    let (connection, client) = ClientStorageConnection::new().unwrap();
    handle
        .send(ClientStorageThreadMessage::NewConnection {
            storage_key: StorageKey::new(origin).unwrap(),
            client,
        })
        .unwrap();
    connection
}

/// Sends a StorageManager request and returns a receiver for its response.
fn storage_manager_request(
    connection: &ClientStorageConnection,
    request: StorageManagerRequest,
) -> mpsc::Receiver<Result<StorageManagerResponse, String>> {
    let (sender, receiver) = mpsc::channel();
    connection.send_request(Request::StorageManager(request), move |response| {
        let _ = sender.send(response.map(|Response::StorageManager(response)| response));
    });
    receiver
}

fn example_origin(url: &str) -> ImmutableOrigin {
    ServoUrl::parse(url).unwrap().origin()
}

#[test]
fn test_connection_storage_manager() {
    install_test_namespace();
    let storage_directory = DataDirectory::temporary_with_fallback(None);
    let handle = start_thread(&storage_directory);
    let connection = connect(&handle, example_origin("https://example.com"));

    let response = storage_manager_request(&connection, StorageManagerRequest::Persisted);
    assert!(matches!(
        response.recv().unwrap(),
        Ok(StorageManagerResponse::Persisted(Ok(false)))
    ));

    let response = storage_manager_request(
        &connection,
        StorageManagerRequest::Persist {
            permission_granted: true,
        },
    );
    assert!(matches!(
        response.recv().unwrap(),
        Ok(StorageManagerResponse::Persist(Ok(true)))
    ));

    let response = storage_manager_request(&connection, StorageManagerRequest::Estimate);
    assert!(matches!(
        response.recv().unwrap(),
        Ok(StorageManagerResponse::Estimate(Ok((_, quota)))) if quota > 0
    ));
}

#[test]
fn test_connection_keeps_order_and_matches_responses() {
    install_test_namespace();
    let storage_directory = DataDirectory::temporary_with_fallback(None);
    let handle = start_thread(&storage_directory);

    // Send requests before the client storage thread knows about the
    // connection, so they are queued by the client and sent once it is
    // connected.
    let (connection, client) = ClientStorageConnection::new().unwrap();
    let before = storage_manager_request(&connection, StorageManagerRequest::Persisted);
    let persist = storage_manager_request(
        &connection,
        StorageManagerRequest::Persist {
            permission_granted: true,
        },
    );
    let after = storage_manager_request(&connection, StorageManagerRequest::Persisted);
    handle
        .send(ClientStorageThreadMessage::NewConnection {
            storage_key: StorageKey::new(example_origin("https://example.com")).unwrap(),
            client,
        })
        .unwrap();

    assert!(matches!(
        after.recv().unwrap(),
        Ok(StorageManagerResponse::Persisted(Ok(true)))
    ));
    assert!(matches!(
        persist.recv().unwrap(),
        Ok(StorageManagerResponse::Persist(Ok(true)))
    ));
    assert!(matches!(
        before.recv().unwrap(),
        Ok(StorageManagerResponse::Persisted(Ok(false)))
    ));
}

#[test]
fn test_connections_are_bound_to_their_storage_key() {
    install_test_namespace();
    let storage_directory = DataDirectory::temporary_with_fallback(None);
    let handle = start_thread(&storage_directory);
    let first = connect(&handle, example_origin("https://example.com"));
    let second = connect(&handle, example_origin("https://example.org"));

    let response = storage_manager_request(
        &first,
        StorageManagerRequest::Persist {
            permission_granted: true,
        },
    );
    assert!(matches!(
        response.recv().unwrap(),
        Ok(StorageManagerResponse::Persist(Ok(true)))
    ));

    let response = storage_manager_request(&second, StorageManagerRequest::Persisted);
    assert!(matches!(
        response.recv().unwrap(),
        Ok(StorageManagerResponse::Persisted(Ok(false)))
    ));
}

#[test]
fn test_connection_released_when_client_goes_away() {
    install_test_namespace();
    let storage_directory = DataDirectory::temporary_with_fallback(None);
    let handle = start_thread(&storage_directory);

    // Build the client end by hand, so we can see when the thread drops its
    // end.
    struct SignalOnDrop(mpsc::Sender<()>);
    impl Drop for SignalOnDrop {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    let (dropped_sender, dropped) = mpsc::channel();
    let signal = SignalOnDrop(dropped_sender);
    let (connected_sender, connected) = mpsc::channel();
    let client = GenericCallback::new(move |message: Result<ToClient, _>| {
        let _ = &signal;
        if let Ok(ToClient::Connected { to_backend }) = message {
            let _ = connected_sender.send(to_backend);
        }
    })
    .unwrap();
    handle
        .send(ClientStorageThreadMessage::NewConnection {
            storage_key: StorageKey::new(example_origin("https://example.com")).unwrap(),
            client,
        })
        .unwrap();

    let to_backend = connected
        .recv_timeout(Duration::from_secs(10))
        .expect("The client storage thread should accept the connection");
    drop(to_backend);
    dropped
        .recv_timeout(Duration::from_secs(10))
        .expect("The client storage thread should release the connection");
}

#[test]
fn test_connection_fails_pending_requests_when_closed() {
    install_test_namespace();
    let storage_directory = DataDirectory::temporary_with_fallback(None);
    let handle = start_thread(&storage_directory);
    let connection = connect(&handle, example_origin("https://example.com"));

    let (sender, receiver) = generic_channel::channel().unwrap();
    handle
        .send(ClientStorageThreadMessage::Exit(sender))
        .unwrap();
    receiver.recv().unwrap();

    // Whether the request is sent before or after the thread dropped the
    // connection, it must fail rather than wait forever.
    let response = storage_manager_request(&connection, StorageManagerRequest::Persisted);
    assert!(
        response
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .is_err()
    );
}

#[test]
fn test_requests_fail_when_connection_is_refused() {
    // The constellation refuses a connection by dropping the client's
    // callback.
    let (connection, client) = ClientStorageConnection::new().unwrap();
    let response = storage_manager_request(&connection, StorageManagerRequest::Persisted);
    drop(client);
    assert!(
        response
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .is_err()
    );
}

#[test]
fn test_no_storage_key_for_opaque_origins() {
    assert!(StorageKey::new(example_origin("data:text/plain,hello")).is_none());
}

#[test]
fn test_closed_connection_still_answers_earlier_requests() {
    install_test_namespace();
    let storage_directory = DataDirectory::temporary_with_fallback(None);
    let handle = start_thread(&storage_directory);

    // Closed before the connection is established.
    let (connection, client) = ClientStorageConnection::new().unwrap();
    let before = storage_manager_request(&connection, StorageManagerRequest::Persisted);
    connection.close();
    let after = storage_manager_request(&connection, StorageManagerRequest::Persisted);
    handle
        .send(ClientStorageThreadMessage::NewConnection {
            storage_key: StorageKey::new(example_origin("https://example.com")).unwrap(),
            client,
        })
        .unwrap();
    assert!(matches!(
        before.recv().unwrap(),
        Ok(StorageManagerResponse::Persisted(Ok(false)))
    ));
    assert!(after.recv().unwrap().is_err());

    // Closed after the connection is established.
    let connection = connect(&handle, example_origin("https://example.com"));
    let first = storage_manager_request(&connection, StorageManagerRequest::Persisted);
    assert!(first.recv().unwrap().is_ok());
    let before = storage_manager_request(&connection, StorageManagerRequest::Estimate);
    connection.close();
    let after = storage_manager_request(&connection, StorageManagerRequest::Estimate);
    assert!(matches!(
        before.recv().unwrap(),
        Ok(StorageManagerResponse::Estimate(Ok(_)))
    ));
    assert!(after.recv().unwrap().is_err());
}
