/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cmp::{Ordering, PartialEq, PartialOrd};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt::{Debug, Display, Formatter};

use malloc_size_of_derive::MallocSizeOf;
use profile_traits::generic_callback::GenericCallback;
use profile_traits::mem::ReportsChan;
use serde::{Deserialize, Serialize};
use servo_base::generic_channel::GenericSender;
use servo_url::origin::ImmutableOrigin;
use uuid::Uuid;

use crate::client_storage::StorageProxyMap;

// TODO Box<dyn Error> is not serializable, fix needs to be found
pub type DbError = String;
/// A DbResult wraps any part of a call that has to reach into the backend (in this case sqlite.rs)
/// These errors could be anything, depending on the backend
pub type DbResult<T> = Result<T, DbError>;

/// Any error from the backend, a super-set of [`DbError`]
#[derive(Clone, Debug, Deserialize, Eq, MallocSizeOf, PartialEq, Serialize)]
pub enum BackendError {
    /// The requested database does not exist
    DbNotFound,
    /// The requested object store does not exist
    StoreNotFound,
    /// The storage quota was exceeded
    QuotaExceeded,
    /// The transaction was aborted
    Abort,
    /// A uniqueness constraint of an index was violated
    Constraint,

    DbErr(DbError),
}

impl From<DbError> for BackendError {
    fn from(value: DbError) -> Self {
        BackendError::DbErr(value)
    }
}

impl Display for BackendError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            BackendError::DbNotFound => write!(f, "DbNotFound"),
            BackendError::StoreNotFound => write!(f, "StoreNotFound"),
            BackendError::QuotaExceeded => write!(f, "QuotaExceeded"),
            BackendError::Abort => write!(f, "Abort"),
            BackendError::Constraint => write!(f, "Constraint"),
            BackendError::DbErr(err) => write!(f, "{err}"),
        }
    }
}

impl Error for BackendError {}

pub type BackendResult<T> = Result<T, BackendError>;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, MallocSizeOf, Serialize)]
pub enum KeyPath {
    String(String),
    Sequence(Vec<String>),
}

// https://www.w3.org/TR/IndexedDB-3/#enumdef-idbtransactionmode
#[derive(Clone, Debug, Deserialize, Eq, MallocSizeOf, PartialEq, Serialize)]
pub enum IndexedDBTxnMode {
    Readonly,
    Readwrite,
    Versionchange,
}

/// <https://www.w3.org/TR/IndexedDB-3/#key-type>
#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub enum IndexedDBKeyType {
    Number(f64),
    String(String),
    Binary(Vec<u8>),
    Date(f64),
    Array(Vec<IndexedDBKeyType>),
    // FIXME:(arihant2math) implment ArrayBuffer
}

/// <https://www.w3.org/TR/IndexedDB-3/#compare-two-keys>
impl PartialOrd for IndexedDBKeyType {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        // 1. Let ta be the type of a.
        // 2. Let tb be the type of b.

        match (self, other) {
            // Step 3: If ta is array and tb is binary, string, date or number, return 1.
            (
                IndexedDBKeyType::Array(_),
                IndexedDBKeyType::Binary(_) |
                IndexedDBKeyType::Date(_) |
                IndexedDBKeyType::Number(_) |
                IndexedDBKeyType::String(_),
            ) => Some(Ordering::Greater),
            // Step 4: If tb is array and ta is binary, string, date or number, return -1.
            (
                IndexedDBKeyType::Binary(_) |
                IndexedDBKeyType::Date(_) |
                IndexedDBKeyType::Number(_) |
                IndexedDBKeyType::String(_),
                IndexedDBKeyType::Array(_),
            ) => Some(Ordering::Less),
            // Step 5: If ta is binary and tb is string, date or number, return 1.
            (
                IndexedDBKeyType::Binary(_),
                IndexedDBKeyType::String(_) |
                IndexedDBKeyType::Date(_) |
                IndexedDBKeyType::Number(_),
            ) => Some(Ordering::Greater),
            // Step 6: If tb is binary and ta is string, date or number, return -1.
            (
                IndexedDBKeyType::String(_) |
                IndexedDBKeyType::Date(_) |
                IndexedDBKeyType::Number(_),
                IndexedDBKeyType::Binary(_),
            ) => Some(Ordering::Less),
            // Step 7: If ta is string and tb is date or number, return 1.
            (
                IndexedDBKeyType::String(_),
                IndexedDBKeyType::Date(_) | IndexedDBKeyType::Number(_),
            ) => Some(Ordering::Greater),
            // Step 8: If tb is string and ta is date or number, return -1.
            (
                IndexedDBKeyType::Date(_) | IndexedDBKeyType::Number(_),
                IndexedDBKeyType::String(_),
            ) => Some(Ordering::Less),
            // Step 9: If ta is date and tb is number, return 1.
            (IndexedDBKeyType::Date(_), IndexedDBKeyType::Number(_)) => Some(Ordering::Greater),
            // Step 10: If tb is date and ta is number, return -1.
            (IndexedDBKeyType::Number(_), IndexedDBKeyType::Date(_)) => Some(Ordering::Less),
            // Step 11 skipped
            // TODO: Likely a tiny bit wrong (use js number comparison)
            (IndexedDBKeyType::Number(a), IndexedDBKeyType::Number(b)) => a.partial_cmp(b),
            // TODO: Likely a tiny bit wrong (use js string comparison)
            (IndexedDBKeyType::String(a), IndexedDBKeyType::String(b)) => a.partial_cmp(b),
            // TODO: Likely a little wrong (use js binary comparison)
            (IndexedDBKeyType::Binary(a), IndexedDBKeyType::Binary(b)) => a.partial_cmp(b),
            (IndexedDBKeyType::Date(a), IndexedDBKeyType::Date(b)) => a.partial_cmp(b),
            // TODO: Probably also wrong (the items in a and b should be compared, double check against the spec)
            (IndexedDBKeyType::Array(a), IndexedDBKeyType::Array(b)) => a.partial_cmp(b),
            // No catch-all is used, rust ensures that all variants are handled
        }
    }
}

impl PartialEq for IndexedDBKeyType {
    fn eq(&self, other: &Self) -> bool {
        let cmp = self.partial_cmp(other);
        match cmp {
            Some(Ordering::Equal) => true,
            Some(Ordering::Less) | Some(Ordering::Greater) => false,
            None => {
                // If we can't compare the two keys, we assume they are not equal.
                false
            },
        }
    }
}

/// <https://www.w3.org/TR/IndexedDB-3/#key-range>
#[derive(Clone, Debug, Default, Deserialize, MallocSizeOf, Serialize)]
pub struct IndexedDBKeyRange {
    pub lower: Option<IndexedDBKeyType>,
    pub upper: Option<IndexedDBKeyType>,
    pub lower_open: bool,
    pub upper_open: bool,
}

impl From<IndexedDBKeyType> for IndexedDBKeyRange {
    fn from(key: IndexedDBKeyType) -> Self {
        IndexedDBKeyRange {
            lower: Some(key.clone()),
            upper: Some(key),
            ..Default::default()
        }
    }
}

impl IndexedDBKeyRange {
    pub fn only(key: IndexedDBKeyType) -> Self {
        Self::from(key)
    }

    pub fn new(
        lower: Option<IndexedDBKeyType>,
        upper: Option<IndexedDBKeyType>,
        lower_open: bool,
        upper_open: bool,
    ) -> Self {
        IndexedDBKeyRange {
            lower,
            upper,
            lower_open,
            upper_open,
        }
    }

    pub fn lower_bound(key: IndexedDBKeyType, open: bool) -> Self {
        IndexedDBKeyRange {
            lower: Some(key),
            upper: None,
            lower_open: open,
            upper_open: true,
        }
    }

    pub fn upper_bound(key: IndexedDBKeyType, open: bool) -> Self {
        IndexedDBKeyRange {
            lower: None,
            upper: Some(key),
            lower_open: true,
            upper_open: open,
        }
    }

    // <https://www.w3.org/TR/IndexedDB-3/#in>
    pub fn contains(&self, key: &IndexedDBKeyType) -> bool {
        // A key is in a key range if both of the following conditions are fulfilled:
        // The lower bound is null, or it is less than key,
        // or it is both equal to key and the lower open flag is unset.
        // The upper bound is null, or it is greater than key,
        // or it is both equal to key and the upper open flag is unset
        let lower_bound_condition = self
            .lower
            .as_ref()
            .is_none_or(|lower| lower < key || (!self.lower_open && lower == key));
        let upper_bound_condition = self
            .upper
            .as_ref()
            .is_none_or(|upper| key < upper || (!self.upper_open && key == upper));
        lower_bound_condition && upper_bound_condition
    }

    pub fn is_singleton(&self) -> bool {
        self.lower.is_some() && self.lower == self.upper && !self.lower_open && !self.upper_open
    }

    pub fn as_singleton(&self) -> Option<&IndexedDBKeyType> {
        if self.is_singleton() {
            return Some(self.lower.as_ref().unwrap());
        }
        None
    }
}

/// <https://w3c.github.io/IndexedDB/#record-snapshot>
#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct IndexedDBRecord {
    pub key: IndexedDBKeyType,
    pub primary_key: IndexedDBKeyType,
    pub value: Vec<u8>,
}

#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct IndexedDBIndex {
    pub name: String,
    pub key_path: KeyPath,
    pub multi_entry: bool,
    pub unique: bool,
}

#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct IndexedDBObjectStore {
    pub name: String,
    pub key_path: Option<KeyPath>,
    pub has_key_generator: bool,
    pub key_generator_current_number: Option<i64>,
    pub indexes: Vec<IndexedDBIndex>,
}

/// Sent to script when an index is created on a non-empty object store
#[derive(Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct IndexPopulationRequest {
    /// The serialized values of the records in the object store.
    pub values: Vec<Vec<u8>>,
    /// Receives the index key of each value
    pub sender: GenericSender<Vec<Option<IndexedDBKeyType>>>,
}

#[derive(Clone, Debug, Deserialize, MallocSizeOf, PartialEq, Serialize)]
pub enum PutItemResult {
    Key(IndexedDBKeyType),
    CannotOverwrite,
}

#[derive(Debug, Deserialize, MallocSizeOf, Serialize)]
pub enum AsyncReadOnlyOperation {
    /// Gets the value associated with the given key in the associated idb data
    GetKey {
        callback: GenericCallback<BackendResult<Option<IndexedDBKeyType>>>,
        key_range: IndexedDBKeyRange,
    },
    GetItem {
        callback: GenericCallback<BackendResult<Option<Vec<u8>>>>,
        key_range: IndexedDBKeyRange,
    },

    GetAllKeys {
        callback: GenericCallback<BackendResult<Vec<IndexedDBKeyType>>>,
        key_range: IndexedDBKeyRange,
        count: Option<u32>,
    },
    GetAllItems {
        callback: GenericCallback<BackendResult<Vec<Vec<u8>>>>,
        key_range: IndexedDBKeyRange,
        count: Option<u32>,
    },

    Count {
        callback: GenericCallback<BackendResult<u64>>,
        key_range: IndexedDBKeyRange,
    },
    Iterate {
        callback: GenericCallback<BackendResult<Vec<IndexedDBRecord>>>,
        key_range: IndexedDBKeyRange,
    },

    /// Gets the primary key of the first record in the given index range
    IndexGetKey {
        callback: GenericCallback<BackendResult<Option<IndexedDBKeyType>>>,
        index_name: String,
        key_range: IndexedDBKeyRange,
    },
    /// Gets the value of the first record in the given index range
    IndexGetItem {
        callback: GenericCallback<BackendResult<Option<Vec<u8>>>>,
        index_name: String,
        key_range: IndexedDBKeyRange,
    },
    IndexGetAllKeys {
        callback: GenericCallback<BackendResult<Vec<IndexedDBKeyType>>>,
        index_name: String,
        key_range: IndexedDBKeyRange,
        count: Option<u32>,
    },
    IndexGetAllItems {
        callback: GenericCallback<BackendResult<Vec<Vec<u8>>>>,
        index_name: String,
        key_range: IndexedDBKeyRange,
        count: Option<u32>,
    },
    IndexCount {
        callback: GenericCallback<BackendResult<u64>>,
        index_name: String,
        key_range: IndexedDBKeyRange,
    },
}

impl AsyncReadOnlyOperation {
    fn notify_error(&self, error: BackendError) {
        let _ = match self {
            Self::GetKey { callback, .. } => callback.send(Err(error)),
            Self::GetItem { callback, .. } => callback.send(Err(error)),
            Self::GetAllKeys { callback, .. } => callback.send(Err(error)),
            Self::GetAllItems { callback, .. } => callback.send(Err(error)),
            Self::Count { callback, .. } => callback.send(Err(error)),
            Self::Iterate { callback, .. } => callback.send(Err(error)),
            Self::IndexGetKey { callback, .. } => callback.send(Err(error)),
            Self::IndexGetItem { callback, .. } => callback.send(Err(error)),
            Self::IndexGetAllKeys { callback, .. } => callback.send(Err(error)),
            Self::IndexGetAllItems { callback, .. } => callback.send(Err(error)),
            Self::IndexCount { callback, .. } => callback.send(Err(error)),
        };
    }
}

#[derive(Debug, Deserialize, MallocSizeOf, Serialize)]
pub enum AsyncReadWriteOperation {
    /// Sets the value of the given key in the associated idb data
    PutItem {
        callback: GenericCallback<BackendResult<PutItemResult>>,
        key: Option<IndexedDBKeyType>,
        value: Vec<u8>,
        should_overwrite: bool,
        /// New object store key generator current number to persist if the put succeeds.
        key_generator_current_number: Option<i64>,
        /// The key of the record in each index of the object store, by index name.
        /// Indexes for which the value has no valid key are omitted.
        index_keys: Vec<(String, IndexedDBKeyType)>,
    },

    /// Removes the key/value pair for the given key in the associated idb data
    RemoveItem {
        callback: GenericCallback<BackendResult<()>>,
        key_range: IndexedDBKeyRange,
    },
    /// Clears all key/value pairs in the associated idb data
    Clear(GenericCallback<BackendResult<()>>),
}

impl AsyncReadWriteOperation {
    fn notify_error(&self, error: BackendError) {
        let _ = match self {
            Self::PutItem { callback, .. } => callback.send(Err(error)),
            Self::RemoveItem { callback, .. } => callback.send(Err(error)),
            Self::Clear(callback) => callback.send(Err(error)),
        };
    }
}

#[derive(Debug, Deserialize, MallocSizeOf, Serialize)]
pub enum AsyncSchemaOperation {
    /// Creates a new index for the database
    CreateIndex {
        callback: GenericCallback<BackendError>,
        /// Asks script for the index keys of the records already in the object store.
        populate_callback: GenericCallback<IndexPopulationRequest>,
        index_name: String,
        key_path: KeyPath,
        unique: bool,
        multi_entry: bool,
    },
    /// Rename an index
    RenameIndex {
        callback: GenericCallback<BackendError>,
        index_name: String,
        new_name: String,
    },
    /// Delete an index
    DeleteIndex {
        callback: GenericCallback<BackendError>,
        index_name: String,
    },
    /// Creates a new store for the database
    CreateObjectStore {
        callback: GenericCallback<BackendError>,
        key_path: Option<KeyPath>,
        auto_increment: bool,
    },
    /// Rename an existing object store in the database
    RenameObjectStore {
        callback: GenericCallback<BackendError>,
        new_name: String,
    },
    /// Delete an existing object store in the database
    DeleteObjectStore {
        callback: GenericCallback<BackendError>,
    },
}

impl AsyncSchemaOperation {
    pub fn notify_error(&self, error: BackendError) {
        match self {
            AsyncSchemaOperation::CreateIndex { .. } |
            AsyncSchemaOperation::RenameIndex { .. } |
            AsyncSchemaOperation::DeleteIndex { .. } => {},
            AsyncSchemaOperation::CreateObjectStore { callback, .. } |
            AsyncSchemaOperation::RenameObjectStore { callback, .. } |
            AsyncSchemaOperation::DeleteObjectStore { callback, .. } => {
                let _ = callback.send(error);
            },
        };
    }
}

/// Operations that are not executed instantly, but rather added to a
/// queue that is eventually run.
#[derive(Debug, Deserialize, MallocSizeOf, Serialize)]
pub enum AsyncOperation {
    ReadOnly(AsyncReadOnlyOperation),
    ReadWrite(AsyncReadWriteOperation),
    Schema(AsyncSchemaOperation),
}

impl AsyncOperation {
    pub fn notify_error(&self, error: BackendError) {
        match self {
            Self::ReadOnly(operation) => operation.notify_error(error),
            Self::ReadWrite(operation) => operation.notify_error(error),
            Self::Schema(operation) => operation.notify_error(error),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, PartialEq, Serialize)]
pub enum CreateObjectResult {
    Created,
    AlreadyExists,
}

#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
/// Messaging used in the context of connection lifecycle management.
pub enum ConnectionMsg {
    /// Error if a DB is opened for a version lower than the current db version.
    VersionError { name: String, id: Uuid },
    /// Opening a connection was aborted.
    AbortError { name: String, id: Uuid },
    /// A newly created connection with a version,
    /// updgraded or not.
    Connection {
        name: String,
        id: Uuid,
        version: u64,
        upgraded: bool,
        // https://w3c.github.io/IndexedDB/#upgrade-transaction-steps
        // Step 3. Set transaction’s scope to connection’s object store set.
        object_store_names: Vec<String>,
    },
    /// An upgrade transaction for a version started.
    Upgrade {
        name: String,
        id: Uuid,
        version: u64,
        old_version: u64,
        transaction: u64,
        // https://w3c.github.io/IndexedDB/#upgrade-transaction-steps
        // Step 3. Set transaction’s scope to connection’s object store set.
        object_store_names: Vec<String>,
    },
    /// A `versionchange` event should be fired for a connection.
    VersionChange {
        /// The id of the connection.
        id: Uuid,
        /// The name of the connection.
        name: String,
        version: u64,
        old_version: u64,
    },
    /// A `blocked` event should be fired for a connection.
    Blocked {
        name: String,
        id: Uuid,
        version: u64,
        old_version: u64,
    },
    /// A backend error related to the database occurred.
    DatabaseError {
        name: String,
        id: Uuid,
        error: BackendError,
    },
    /// Ask script to recheck whether a transaction can commit now.
    TxnMaybeCommit { db_name: String, txn: u64 },
}

#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct TxnCompleteMsg {
    pub origin: ImmutableOrigin,
    pub db_name: String,
    pub txn: u64,
    pub result: BackendResult<()>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct DatabaseInfo {
    pub name: String,
    pub version: u64,
}

#[derive(Debug, Deserialize, Serialize)]
pub enum SyncOperation {
    /// Gets existing databases.
    GetDatabases(
        GenericCallback<BackendResult<Vec<DatabaseInfo>>>,
        ImmutableOrigin,
    ),
    /// Upgrades the version of the database
    UpgradeVersion(
        /// Sender to send new version as the result of the operation
        GenericSender<BackendResult<u64>>,
        ImmutableOrigin,
        String, // Database
        u64,    // Serial number for the transaction
        u64,    // Version to upgrade to
    ),
    /// Get object store info
    GetObjectStore(
        GenericSender<BackendResult<IndexedDBObjectStore>>,
        ImmutableOrigin,
        String, // Database
        String, // Store
    ),
    /// Commits changes of a transaction to the database
    Commit(
        GenericCallback<TxnCompleteMsg>,
        ImmutableOrigin,
        String, // Database
        u64,    // Transaction serial number
    ),
    /// Aborts a transaction in the backend
    Abort(
        GenericCallback<TxnCompleteMsg>,
        ImmutableOrigin,
        String, // Database
        u64,    // Transaction serial number
    ),
    /// Upgrade transaction finished after its event was fired in script.
    UpgradeTransactionFinished {
        origin: ImmutableOrigin,
        db_name: String,
        txn: u64,
        committed: bool,
    },
    /// <https://w3c.github.io/IndexedDB/#transaction-lifetime
    /// Step 3:
    /// When each request associated with a transaction is processed,
    /// a success or error event will be fired. While the event is
    /// being dispatched, the transaction state is set to active, allowing
    /// additional requests to be made against the transaction. Once the
    /// event dispatch is complete, the transaction’s state is set to inactive again.
    RequestHandled {
        origin: ImmutableOrigin,
        db_name: String,
        txn: u64,
        request_id: u64,
    },
    CreateTransaction {
        sender: GenericSender<BackendResult<u64>>,
        origin: ImmutableOrigin,
        db_name: String,
        mode: IndexedDBTxnMode,
        scope: Vec<String>,
    },
    /// Request script to recheck transaction commit eligibility.
    TxnMaybeCommit {
        origin: ImmutableOrigin,
        db_name: String,
        txn: u64,
    },
    TransactionFinished {
        origin: ImmutableOrigin,
        db_name: String,
        txn: u64,
    },

    CloseDatabase(
        ImmutableOrigin,
        Uuid,
        String, // Database
    ),

    OpenDatabase(
        // Callback for the result.
        GenericCallback<ConnectionMsg>,
        // Origin of the request.
        ImmutableOrigin,
        // Name of the database.
        String,
        // Requested db version(optional).
        Option<u64>,
        // The id of the request.
        Uuid,
        // The Storage proxy map.
        StorageProxyMap,
    ),

    /// Deletes the database
    DeleteDatabase(
        GenericCallback<BackendResult<u64>>,
        ImmutableOrigin,
        // Database name.
        String,
        // The Storage proxy map.
        StorageProxyMap,
        Uuid,
    ),

    /// Returns the version of the database
    Version(
        GenericSender<BackendResult<u64>>,
        ImmutableOrigin,
        String, // Database
    ),

    /// Abort pending database upgrades
    AbortPendingUpgrades {
        pending_upgrades: HashMap<String, HashSet<Uuid>>,
        origin: ImmutableOrigin,
        proxy_map: StorageProxyMap,
    },

    NotifyEndOfVersionChange {
        id: Uuid,
        name: String,
        old_version: u64,
        origin: ImmutableOrigin,
    },

    /// Send a reply when done cleaning up thread resources and then shut it down
    Exit(GenericSender<()>),
}

#[derive(Debug, Deserialize, Serialize)]
pub enum IndexedDBThreadMsg {
    Sync(SyncOperation),
    Async(
        ImmutableOrigin,
        String, // Database
        String, // ObjectStore
        u64,    // Serial number of the transaction that requests this operation
        u64,    // Monotonic request id in the transaction
        IndexedDBTxnMode,
        AsyncOperation,
    ),
    AsyncSchemaOperation {
        origin: ImmutableOrigin,
        database_name: String,
        store_name: String,
        operation: AsyncSchemaOperation,
        transaction_serial_number: u64,
    },
    EngineTxnBatchComplete {
        origin: ImmutableOrigin,
        db_name: String,
        txn: u64,
    },

    /// Measure memory used by this thread and send the report over the provided channel.
    CollectMemoryReport(ReportsChan),
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn test_as_singleton() {
        let key = IndexedDBKeyType::Number(1.0);
        let key2 = IndexedDBKeyType::Number(2.0);
        let range = IndexedDBKeyRange::only(key.clone());
        assert!(range.is_singleton());
        assert!(range.as_singleton().is_some());
        let range = IndexedDBKeyRange::new(Some(key), Some(key2.clone()), false, false);
        assert!(!range.is_singleton());
        assert!(range.as_singleton().is_none());
        let full_range = IndexedDBKeyRange::new(None, None, false, false);
        assert!(!full_range.is_singleton());
        assert!(full_range.as_singleton().is_none());
    }
}
