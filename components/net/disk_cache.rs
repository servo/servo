/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Main Disk Cache implementation
//! The disk cache consists of two parts
//! 1. Storing
//! 2. Receiving
//!
//! ## Storing:
//! - For every request, construct a [`CacheStorage`] and [`CacheStorageReceiver`]. The [`CacheStorage`] is used to send encoded chunks to the sqlite cache in a special table `disk_cache_encoded`.
//!   The [`CacheStorage`] lives on the decoder side and sends the message to the [`CacheStorageReceiver`] which just puts them into the sqlite database.
//! - After a Request is finished, we mark all the values as valid, ready to be restored from.
//! - When a entry is evicted from the memory cache it ends up here, where we remove the body and store the rest of it in `disk_cache` table (serialized).
//!
//! ## Restoring
//! - We restore an entry by getting all the values form the `disk_cache_encoded`, concatenate them and decode the data with the same decoder.
//! - Then we get the serialized body from `disk_cache` (which contains the headers and other values), put the decoded body in it and send it to the memory cache.
//! - We remove the encoded values from `disk_cache_encoded` and the decoded body from `disk_cache`.
//!
//! ## Bookkeeping
//! - The cache has an additional in memory data structure to do the bookkeeping, i.e., knowing the size of the entries useful for removing them.

use std::collections::HashMap;
use std::ops::Sub;
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use itertools::Itertools;
use log::error;
use malloc_size_of_derive::MallocSizeOf;
use net_traits::response::ResponseBody;
use sea_query::{
    ColumnDef, Expr, ExprTrait, Func, Iden, OnConflict, Order, Query, SqliteQueryBuilder, Table,
};
use sea_query_rusqlite::RusqliteBinder;
use servo_config::pref;
use servo_url::ServoUrl;
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{Mutex as TokioMutex, RwLock as TokioRwLock};
use url::Url;

use crate::async_runtime;
use crate::decoder::DecoderType;
use crate::http_cache::{CacheEntry, CacheKey, CachedResource};
use crate::test::HttpState;

#[derive(Debug, Clone)]
pub(crate) enum InnerDecoderType {
    Plain,
    Gzip,
    Brotli,
    Deflate,
    Zstd,
}

impl From<Option<DecoderType>> for InnerDecoderType {
    fn from(value: Option<DecoderType>) -> Self {
        match value {
            Some(DecoderType::Gzip) => InnerDecoderType::Gzip,
            Some(DecoderType::Brotli) => InnerDecoderType::Brotli,
            Some(DecoderType::Deflate) => InnerDecoderType::Deflate,
            Some(DecoderType::Zstd) => InnerDecoderType::Zstd,
            None => InnerDecoderType::Plain,
        }
    }
}

impl InnerDecoderType {
    fn to_u64(&self) -> i32 {
        match self {
            InnerDecoderType::Plain => 0,
            InnerDecoderType::Gzip => 1,
            InnerDecoderType::Brotli => 2,
            InnerDecoderType::Deflate => 3,
            InnerDecoderType::Zstd => 4,
        }
    }

    fn from_u64(u: u64) -> Option<Self> {
        match u {
            0 => Some(InnerDecoderType::Plain),
            1 => Some(InnerDecoderType::Gzip),
            2 => Some(InnerDecoderType::Brotli),
            3 => Some(InnerDecoderType::Deflate),
            4 => Some(InnerDecoderType::Zstd),
            _ => None,
        }
    }
}

enum CacheStorageMessage {
    Data(Bytes),
    Exit,
}

/// The main class to send encoded bytes to the CacheStorage of in progress requests.
pub(crate) struct CacheStorage {
    sender: Option<UnboundedSender<CacheStorageMessage>>,
}

/// The other half of [`CacheStorage`], responsible for putting the bytes in the database.
struct CacheStorageReceiver {
    key: CacheKey,
    disk_cache: Weak<DiskCache>,
    decoder_type: InnerDecoderType,
    row_id: u32,
}

impl CacheStorage {
    pub(crate) fn new(
        key: CacheKey,
        state: Arc<HttpState>,
        decoder_type: InnerDecoderType,
    ) -> Self {
        let disk_cache = state.http_cache.disk_cache();

        if let Some(disk_cache) = disk_cache {
            let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();

            let mut store = CacheStorageReceiver {
                key,
                disk_cache: Arc::downgrade(&disk_cache),
                decoder_type,
                row_id: 0,
            };

            tokio::spawn(async move {
                if store.delete_old_data().await.is_err() {
                    return;
                }
                while let Some(msg) = receiver.recv().await {
                    match msg {
                        CacheStorageMessage::Data(bytes) => store.store_bytes(&bytes).await,
                        CacheStorageMessage::Exit => {
                            store.finish().await;
                        },
                    }
                }
            });

            CacheStorage {
                sender: Some(sender),
            }
        } else {
            CacheStorage { sender: None }
        }
    }

    /// Send data to the cache
    pub(crate) fn send(&self, bytes: &Bytes) {
        // If we have error in sending it means our channel is closed, meaning we should continue normally.
        if let Some(sender) = &self.sender {
            let _ = sender.send(CacheStorageMessage::Data(bytes.clone()));
        }
    }

    /// the request finishes successful
    pub(crate) fn finish(&self) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(CacheStorageMessage::Exit);
        }
    }
}

impl CacheStorageReceiver {
    /// Delete data that is not finished for the same [`CacheKey`]
    async fn delete_old_data(&self) -> Result<(), ()> {
        if let Some(disk_cache) = self.disk_cache.upgrade() {
            let mut inner = disk_cache.inner.lock().await;
            let (query, params) = Query::delete()
                .from_table(DiskCacheEncodedTable::Table)
                .and_where(Expr::col(DiskCacheEncodedTable::Key).eq(self.key.as_ref()))
                .build_rusqlite(SqliteQueryBuilder);

            let _ = inner.entries.remove(&self.key);

            if let Err(e) = inner.database.execute(query.as_str(), &*params.as_params()) {
                log::error!(
                    "Could not store partials encoded values for url {:?} with error {:?}. Ignoring.",
                    self.key,
                    e
                );
                Err(())
            } else {
                Ok(())
            }
        } else {
            Err(())
        }
    }

    /// Store the given bytes in the database
    async fn store_bytes(&mut self, bytes: &Bytes) {
        if let Some(disk_cache) = self.disk_cache.upgrade() {
            let mut disk_cache = disk_cache.inner.lock().await;
            let serialized_bytes = postcard::to_stdvec(bytes).unwrap();
            let serialized_len = serialized_bytes.len();

            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(0);
            let (query, params) = Query::insert()
                .into_table(DiskCacheEncodedTable::Table)
                .columns([
                    DiskCacheEncodedTable::Key,
                    DiskCacheEncodedTable::Index,
                    DiskCacheEncodedTable::DecoderType,
                    DiskCacheEncodedTable::Data,
                    DiskCacheEncodedTable::InsertionTimestamp,
                ])
                .values_panic([
                    self.key.as_ref().into(),
                    self.row_id.into(),
                    self.decoder_type.to_u64().into(),
                    serialized_bytes.into(),
                    timestamp.into(),
                ])
                .build_rusqlite(SqliteQueryBuilder);

            if disk_cache
                .database
                .execute(query.as_str(), &*params.as_params())
                .is_err()
            {
                log::error!("Could not store bytes in encoded table");
            }
            self.row_id += 1;

            let metadata = disk_cache.entries.entry(self.key.clone()).or_default();
            metadata.size += serialized_len;
            let duration = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            metadata.last_accessed = Some(duration);
        }
    }

    /// Mark the rows in the table as finished, i.e, ready to be restored from.
    async fn finish(&mut self) {
        if let Some(disk_cache) = self.disk_cache.upgrade() {
            let disk_cache = disk_cache.inner.lock().await;
            let (query, params) = Query::update()
                .table(DiskCacheEncodedTable::Table)
                .values([(DiskCacheEncodedTable::InProgress, false.into())])
                .and_where(Expr::col(DiskCacheEncodedTable::Key).eq(self.key.as_ref()))
                .build_rusqlite(SqliteQueryBuilder);

            if disk_cache
                .database
                .execute(query.as_str(), &*params.as_params())
                .is_err()
            {
                log::error!("Could not finish storing encoded table row");
            }
        }
    }
}

#[derive(Debug, Default, MallocSizeOf)]
pub struct DiskCacheMetadata {
    /// The size of the entry in encoded bytes. This does not include the bytes needed to store other information.
    size: usize,
    /// Last read or inserted as duration from unix epoch.
    last_accessed: Option<Duration>,
}

fn restore_metadata_from_disk(
    entries: &mut HashMap<CacheKey, DiskCacheMetadata>,
    db: &rusqlite::Connection,
) {
    let (query, params) = Query::select()
        .columns([
            DiskCacheEncodedTable::InsertionTimestamp,
            DiskCacheEncodedTable::Key,
            DiskCacheEncodedTable::Data,
        ])
        .from(DiskCacheEncodedTable::Table)
        .build_rusqlite(SqliteQueryBuilder);
    let Ok(mut statement) = db.prepare(query.as_str()) else {
        // Database probably not initialized yet
        return;
    };

    let value_iter = statement
        .query_map(&*params.as_params(), |row| {
            Ok((
                row.get_unwrap::<_, usize>(DiskCacheEncodedTable::InsertionTimestamp.unquoted()),
                row.get_unwrap::<_, String>(DiskCacheEncodedTable::Key.unquoted()),
                row.get_unwrap::<_, Vec<u8>>(DiskCacheEncodedTable::Data.unquoted()),
            ))
        })
        .unwrap();
    for (timestamp, key, data) in value_iter.flatten() {
        let key_servo_url: ServoUrl = Url::parse(&key).unwrap().into();
        entries
            .entry(key_servo_url.into())
            .and_modify(|metadata| metadata.size += data.len())
            .or_insert(DiskCacheMetadata {
                size: data.len(),
                last_accessed: Some(Duration::from_secs(timestamp as u64)),
            });
    }
}

/// The inner part of a `DiskCache`. This data structure stores the state of the cache, so if other
/// instances share the same underlying SQLite database, care must be taken to ensure consistency.
#[derive(MallocSizeOf)]
pub struct DiskCacheInner {
    entries: HashMap<CacheKey, DiskCacheMetadata>,
    #[ignore_malloc_size_of = "Find a better way"]
    database: rusqlite::Connection,
}

#[derive(MallocSizeOf)]
/// A struct representing the disk cache.
pub struct DiskCache {
    path: PathBuf,
    max_size: usize,
    /// The non constant data.
    inner: TokioMutex<DiskCacheInner>,
}

enum DiskCacheEncodedTable {
    Table,
    Key,
    Index,
    DecoderType,
    Data,
    InsertionTimestamp,
    InProgress,
}

impl Iden for DiskCacheEncodedTable {
    fn unquoted(&self) -> &str {
        match self {
            DiskCacheEncodedTable::Table => "disk_cache_encoded",
            DiskCacheEncodedTable::Key => "key",
            DiskCacheEncodedTable::Index => "index",
            DiskCacheEncodedTable::DecoderType => "decoder_type",
            DiskCacheEncodedTable::Data => "data",
            DiskCacheEncodedTable::InsertionTimestamp => "insertion_timestamp",
            DiskCacheEncodedTable::InProgress => "in_progress",
        }
    }
}

/// Identifications for sea_query of the cache table.
enum DiskCacheTable {
    Table,
    Key,
    Data,
    Size,
    InsertionTimestamp,
}

// Mapping between Enum variant and its corresponding string value
impl Iden for DiskCacheTable {
    fn unquoted(&self) -> &str {
        match self {
            DiskCacheTable::Table => "disk_cache",
            DiskCacheTable::Key => "key",
            DiskCacheTable::Data => "data",
            DiskCacheTable::Size => "size",
            DiskCacheTable::InsertionTimestamp => "insertion_timestamp",
        }
    }
}

impl DiskCache {
    /// Try to create a new [`DiskCache`], returning `None` if this fails. This creates the SQLite
    /// table in the cache file if it does not exist and starts a database connection.
    pub(crate) fn new(cache_directory: PathBuf) -> Option<Arc<DiskCache>> {
        let disk_cache_path = cache_directory.join("cache.sqlite3");
        let Ok(max_disk_cache_size) = pref!(network_http_disk_cache_size).try_into() else {
            return None;
        };

        let Ok(database) = rusqlite::Connection::open(&disk_cache_path) else {
            error!("Could not open disk cache database");
            return None;
        };

        let _ = database.execute_batch("PRAGMA journal_mode = WAL;PRAGMA synchronous =  NORMAL");
        let query = Table::create()
            .table(DiskCacheTable::Table)
            .if_not_exists()
            .col(
                ColumnDef::new(DiskCacheTable::Key)
                    .text()
                    .not_null()
                    .primary_key(),
            )
            .col(ColumnDef::new(DiskCacheTable::Data).blob().not_null())
            .col(ColumnDef::new(DiskCacheTable::Size).integer().not_null())
            .col(
                ColumnDef::new(DiskCacheTable::InsertionTimestamp)
                    .integer()
                    .not_null(),
            )
            .build(SqliteQueryBuilder);
        if let Err(e) = database.execute(query.as_str(), ()) {
            error!("Could not create table. DB Error {:?}", e);
            return None;
        }

        // Making blob table
        let query = Table::create()
            .table(DiskCacheEncodedTable::Table)
            .if_not_exists()
            .col(ColumnDef::new(DiskCacheEncodedTable::Key).text().not_null())
            .col(
                ColumnDef::new(DiskCacheEncodedTable::Index)
                    .integer()
                    .not_null(),
            )
            .col(
                ColumnDef::new(DiskCacheEncodedTable::DecoderType)
                    .integer()
                    .not_null(),
            )
            .col(
                ColumnDef::new(DiskCacheEncodedTable::Data)
                    .blob()
                    .not_null(),
            )
            .col(
                ColumnDef::new(DiskCacheEncodedTable::InsertionTimestamp)
                    .integer()
                    .not_null(),
            )
            .col(
                ColumnDef::new(DiskCacheEncodedTable::InProgress)
                    .boolean()
                    .not_null()
                    .default(true),
            )
            .build(SqliteQueryBuilder);
        if let Err(e) = database.execute(query.as_str(), ()) {
            error!("Could not create table. DB Error {:?}", e);
            return None;
        }

        let mut entries = Default::default();
        restore_metadata_from_disk(&mut entries, &database);

        let inner = DiskCacheInner { entries, database };
        let disk_cache_data = std::sync::Arc::new(DiskCache {
            inner: TokioMutex::new(inner),
            path: disk_cache_path,
            max_size: max_disk_cache_size,
        });

        let disk_cache_data_clone = disk_cache_data.clone();
        async_runtime::spawn_task(async move {
            disk_cache_data_clone.clean_stale_encoded_values().await
        });

        Some(disk_cache_data)
    }

    /// Removes encoded values that are not finished and older than a day.
    async fn clean_stale_encoded_values(&self) {
        let inner = self.inner.lock().await;
        let time_trim = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .sub(Duration::from_secs(24 * 60 * 60));
        let (query, params) = Query::delete()
            .from_table(DiskCacheEncodedTable::Table)
            .and_where(Expr::col(DiskCacheEncodedTable::InProgress).eq(true))
            .and_where(
                Expr::col(DiskCacheEncodedTable::InsertionTimestamp).lte(time_trim.as_secs()),
            )
            .build_rusqlite(SqliteQueryBuilder);

        let _ = inner.database.execute(&query, &*params.as_params());
    }

    /// Get the decoded bytes from the database.
    async fn get_encoded_data(
        &self,
        key: CacheKey,
        decoder_type: &mut InnerDecoderType,
    ) -> Option<Vec<u8>> {
        let inner = self.inner.lock().await;
        let (query, query_values) = Query::select()
            .columns([
                DiskCacheEncodedTable::Index,
                DiskCacheEncodedTable::DecoderType,
                DiskCacheEncodedTable::Data,
                DiskCacheEncodedTable::InsertionTimestamp,
            ])
            .from(DiskCacheEncodedTable::Table)
            .and_where(Expr::col(DiskCacheEncodedTable::Key).eq(key.as_ref()))
            .and_where(Expr::col(DiskCacheEncodedTable::InProgress).eq(false))
            .order_by_columns([(DiskCacheEncodedTable::Index, Order::Asc)])
            .build_rusqlite(SqliteQueryBuilder);

        let mut st = inner.database.prepare(query.as_str()).ok()?;
        let data_iter = st
            .query_map(&*query_values.as_params(), |row| {
                let data: Vec<u8> = row.get_unwrap(DiskCacheEncodedTable::Data.quoted().as_ref());
                *decoder_type = InnerDecoderType::from_u64(row.get_unwrap("decoder_type")).unwrap();
                Ok(data)
            })
            .unwrap();

        Some(
            data_iter
                .map(|bytes| postcard::from_bytes(&bytes.unwrap()).unwrap())
                .flat_map(|bytes: Bytes| bytes)
                .collect(),
        )
    }

    /// Decodes the data with the decoder given by [`decoder_type`].
    async fn decode_data(
        &self,
        decoder_type: InnerDecoderType,
        encoded_data: Vec<u8>,
    ) -> Option<Vec<u8>> {
        if encoded_data.is_empty() {
            return None;
        }

        Some(match decoder_type {
            InnerDecoderType::Plain => encoded_data,
            InnerDecoderType::Gzip => {
                let mut final_data = Vec::new();
                async_compression::tokio::bufread::GzipDecoder::new(&*encoded_data)
                    .read_to_end(&mut final_data)
                    .await
                    .ok()?;
                final_data
            },
            InnerDecoderType::Brotli => {
                let mut final_data = Vec::new();
                async_compression::tokio::bufread::BrotliDecoder::new(&*encoded_data)
                    .read_to_end(&mut final_data)
                    .await
                    .ok()?;
                final_data
            },
            InnerDecoderType::Deflate => {
                let mut final_data = Vec::new();
                async_compression::tokio::bufread::ZlibDecoder::new(&*encoded_data)
                    .read_to_end(&mut final_data)
                    .await
                    .ok()?;
                final_data
            },
            InnerDecoderType::Zstd => {
                let mut final_data = Vec::new();
                async_compression::tokio::bufread::ZstdDecoder::new(&*encoded_data)
                    .read_to_end(&mut final_data)
                    .await
                    .ok()?;
                final_data
            },
        })
    }

    /// Restores a cache entry from the disk if it exists.
    /// This does _not_ delete the entry from disk.
    #[servo_tracing::instrument(skip(self))]
    pub(crate) async fn get(&self, key: CacheKey) -> Option<Arc<TokioRwLock<Vec<CachedResource>>>> {
        let decoded_data = {
            let mut decoder_type = InnerDecoderType::Plain;
            let encoded_data = self
                .get_encoded_data(key.clone(), &mut decoder_type)
                .await?;
            self.decode_data(decoder_type, encoded_data).await?
        };

        let deserialized_vec_cached_response = {
            let inner = self.inner.lock().await;
            let (query, query_values) = Query::select()
                .columns([DiskCacheTable::Data])
                .from(DiskCacheTable::Table)
                .and_where(Expr::col(DiskCacheTable::Key).eq(key.as_ref()))
                .build_rusqlite(SqliteQueryBuilder);

            let mut st = inner.database.prepare(query.as_str()).ok()?;
            let cached_resource_data: Vec<u8> = st
                .query_one(&*query_values.as_params(), |row| {
                    Ok(row.get_unwrap(DiskCacheEncodedTable::Data.unquoted()))
                })
                .ok()?;

            let Ok(value) = postcard::from_bytes::<Vec<CachedResource>>(&cached_resource_data)
            else {
                log::error!("Could not deserialize cached resource");
                return None;
            };
            std::sync::Arc::new(TokioRwLock::new(value))
        };
        {
            let v = deserialized_vec_cached_response.read().await;
            // The resources are more than one vector, so we stored them completely decoded.
            if v.len() == 1 {
                *v[0].body().lock() = ResponseBody::Done(decoded_data);
            }
        }

        // update times
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let inner = self.inner.lock().await;
        let (query, query_values) = Query::update()
            .table(DiskCacheEncodedTable::Table)
            .values([(DiskCacheEncodedTable::InsertionTimestamp, now.into())])
            .and_where(Expr::col(DiskCacheEncodedTable::Key).eq(key.as_ref()))
            .build_rusqlite(SqliteQueryBuilder);

        if inner
            .database
            .execute(query.as_str(), &*query_values.as_params())
            .is_err()
        {
            log::error!("Could not update timestamp in cache");
        }

        Some(deserialized_vec_cached_response)
    }

    async fn has_encoded_queries_for_key(&self, key: CacheKey) -> Option<bool> {
        let inner = self.inner.lock().await;
        let (query, query_values) = Query::select()
            .expr(Func::sum(Expr::col(DiskCacheEncodedTable::Index)))
            .from(DiskCacheEncodedTable::Table)
            .and_where(Expr::col(DiskCacheEncodedTable::Key).eq(key.as_ref()))
            .build_rusqlite(SqliteQueryBuilder);

        let mut st = inner.database.prepare(query.as_str()).ok()?;
        let count: usize = st
            .query_one(&*query_values.as_params(), |row| Ok(row.get_unwrap(0)))
            .ok()?;

        Some(count > 0)
    }

    /// Stores a [`CacheEntry`]` to disk.
    #[servo_tracing::instrument(skip(self))]
    pub(crate) async fn store(&self, key: CacheKey, entry: CacheEntry) {
        let mut entry = entry.write().await;
        if entry
            .iter()
            .any(|cached_resource| !cached_resource.is_done())
        {
            return;
        }

        let has_encoded_queries = self
            .has_encoded_queries_for_key(key.clone())
            .await
            .unwrap_or(false);

        // If the body has the encoded queries we do not want to store the uncompressed body.
        if has_encoded_queries {
            for cached_resource in entry.iter_mut() {
                *cached_resource.body().lock() = ResponseBody::Done(vec![]);
            }
        }

        let Ok(data) = postcard::to_stdvec(&*entry) else {
            error!("Could not deserialize value");
            return;
        };

        {
            let mut inner = self.inner.lock().await;
            let data_size: u32 = data.len().try_into().unwrap();

            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(0);
            let (query, params) = Query::insert()
                .into_table(DiskCacheTable::Table)
                .columns([
                    DiskCacheTable::Key,
                    DiskCacheTable::Data,
                    DiskCacheTable::Size,
                    DiskCacheTable::InsertionTimestamp,
                ])
                .on_conflict(
                    OnConflict::column(DiskCacheTable::Key)
                        .update_columns([
                            DiskCacheTable::Data,
                            DiskCacheTable::Size,
                            DiskCacheTable::InsertionTimestamp,
                        ])
                        .to_owned(),
                )
                .values_panic([
                    key.as_ref().into(),
                    data.into(),
                    data_size.into(),
                    timestamp.into(),
                ])
                .build_rusqlite(SqliteQueryBuilder);

            if let Err(e) = inner.database.execute(query.as_str(), &*params.as_params()) {
                error!("Could not insert cache data. Error {}", e);
            }
            inner.entries.insert(
                key,
                DiskCacheMetadata {
                    size: data_size as usize,
                    last_accessed: Some(Duration::from_secs(timestamp)),
                },
            );
        }
        self.delete_until_cache_size().await;
    }

    /// Deletes data from the cache until the size is <= max_size
    #[servo_tracing::instrument(skip(self))]
    async fn delete_until_cache_size(&self) {
        let mut inner = self.inner.lock().await;
        let mut current_size: usize = inner.entries.values().map(|metadata| metadata.size).sum();
        println!("ff {:?}", inner.entries);
        if current_size <= self.max_size {
            return;
        }

        let sorted_by_data = inner
            .entries
            .iter()
            .map(|(key, metadata)| (metadata.last_accessed.unwrap(), key))
            .sorted_by_cached_key(|(last_accessed, _key)| *last_accessed)
            .map(|(_last_accessed, key)| key)
            .cloned()
            .collect::<Vec<_>>();

        for cache_key in sorted_by_data {
            if current_size <= self.max_size {
                return;
            }

            println!(
                "Deleting cache key {cache_key:?}, size {current_size}, max_size {}",
                self.max_size
            );
            let (query, values) = Query::delete()
                .from_table(DiskCacheTable::Table)
                .and_where(Expr::col(DiskCacheTable::Key).eq(cache_key.as_ref()))
                .build_rusqlite(SqliteQueryBuilder);
            if inner
                .database
                .execute(query.as_str(), &*values.as_params())
                .is_err()
            {
                log::error!("Could not delete disk cache for {:?}", cache_key);
            }
            let (query, values) = Query::delete()
                .from_table(DiskCacheEncodedTable::Table)
                .and_where(Expr::col(DiskCacheEncodedTable::Key).eq(cache_key.as_ref()))
                .build_rusqlite(SqliteQueryBuilder);
            if inner
                .database
                .execute(query.as_str(), &*values.as_params())
                .is_err()
            {
                log::error!("Could not delete encoded disk cache for {:?}", cache_key);
            }

            let removed_entry = inner.entries.remove(&cache_key);
            current_size -= removed_entry.unwrap().size;
        }
    }

    /// Clears the disk cache.
    /// Should only be called in sync context and will panic otherwise.
    #[servo_tracing::instrument(skip(self))]
    pub(crate) fn clear(&self) {
        let mut inner = self.inner.blocking_lock();
        let (query, params) = Query::delete()
            .from_table(DiskCacheTable::Table)
            .build_rusqlite(SqliteQueryBuilder);
        if inner
            .database
            .execute(query.as_str(), &*params.as_params())
            .is_err()
        {
            error!("Could not clear disk cache");
        }

        let (query, params) = Query::delete()
            .from_table(DiskCacheEncodedTable::Table)
            .build_rusqlite(SqliteQueryBuilder);
        if inner
            .database
            .execute(query.as_str(), &*params.as_params())
            .is_err()
        {
            error!("Could not delete encoded part of disk cache");
        }

        inner.entries.clear();
    }

    #[cfg(feature = "test-util")]
    pub fn inner(&self) -> &TokioMutex<DiskCacheInner> {
        &self.inner
    }

    #[cfg(feature = "test-util")]
    /// Do not call in async context
    pub fn values_in_database(&self) -> Vec<TestDiskCacheEntry> {
        let (query, params) = Query::select()
            .columns([
                DiskCacheEncodedTable::Index,
                DiskCacheEncodedTable::InProgress,
                DiskCacheEncodedTable::InsertionTimestamp,
                DiskCacheEncodedTable::Key,
                DiskCacheEncodedTable::Data,
            ])
            .from(DiskCacheEncodedTable::Table)
            .build_rusqlite(SqliteQueryBuilder);
        let inner = self.inner.blocking_lock();
        let mut statement = inner.database.prepare(query.as_str()).unwrap();

        let value_iter = statement
            .query_map(&*params.as_params(), |row| {
                Ok(TestDiskCacheEntry {
                    index: row.get_unwrap(DiskCacheEncodedTable::Index.unquoted()),
                    in_progress: row.get_unwrap(DiskCacheEncodedTable::InProgress.unquoted()),
                    insertion_timestamp: row
                        .get_unwrap(DiskCacheEncodedTable::InsertionTimestamp.unquoted()),
                    key: ServoUrl::from_url(
                        url::Url::parse(
                            row.get_unwrap::<_, String>(DiskCacheEncodedTable::Key.unquoted())
                                .as_str(),
                        )
                        .unwrap(),
                    )
                    .into(),
                    data: row.get_unwrap(DiskCacheEncodedTable::Data.unquoted()),
                })
            })
            .unwrap()
            .flatten();
        value_iter.collect()
    }

    #[cfg(feature = "test-util")]
    pub fn keys_in_database(&self) -> Vec<CacheKey> {
        use url::Url;

        let (query, params) = Query::select()
            .columns([DiskCacheTable::Key])
            .from(DiskCacheTable::Table)
            .build_rusqlite(SqliteQueryBuilder);
        let inner = self.inner.blocking_lock();
        let mut statement = inner.database.prepare(query.as_str()).unwrap();
        statement
            .query_map(&*params.as_params(), |row| Ok(row.get_unwrap("key")))
            .unwrap()
            .flatten()
            .flat_map(|string: String| Url::parse(&string))
            .map(|url| CacheKey::from(ServoUrl::from_url(url)))
            .collect()
    }
}

#[cfg(feature = "test-util")]
#[derive(Debug)]
pub struct TestDiskCacheEntry {
    pub index: usize,
    pub in_progress: bool,
    pub insertion_timestamp: usize,
    pub key: CacheKey,
    pub data: Vec<u8>,
}
