/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use log::error;
use malloc_size_of_derive::MallocSizeOf;
use rusqlite::Row;
use servo_config::pref;
use servo_url::ServoUrl;
use tokio::sync::{Mutex as TokioMutex, RwLock as TokioRwLock};

use crate::http_cache::{CacheEntry, CacheKey, CachedResource};

#[derive(MallocSizeOf)]
pub(crate) struct DiskCacheMetadata {
    key: CacheKey,
    /// The size of the serialization or the exact size from the cache metadata.
    size: usize,
}

impl From<&Row<'_>> for DiskCacheMetadata {
    fn from(row: &Row) -> Self {
        let s: String = row.get_unwrap("key");
        Self {
            key: CacheKey::from_url(ServoUrl::parse(&s).unwrap()),
            size: row.get_unwrap("size"),
        }
    }
}

/// The inner part of a `DiskCache`. This data structure stores the state of the cache, so if other
/// instances share the same underlying SQLite database, care must be taken to ensure consistency.
#[derive(MallocSizeOf)]
struct DiskCacheInner {
    entries: VecDeque<DiskCacheMetadata>,
    size: usize,
    #[ignore_malloc_size_of = "Find a better way"]
    db: rusqlite::Connection,
}

#[derive(MallocSizeOf)]
/// A struct representing the disk cache.
pub struct DiskCache {
    path: PathBuf,
    max_size: usize,
    // the non constant data.
    inner: TokioMutex<DiskCacheInner>,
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

        let _ = database.execute("PRAGMA journal_mode = WAL;", ());
        if let Err(e) = database.execute(
            "CREATE TABLE IF NOT EXISTS disk_cache (
                 key TEXT NOT NULL PRIMARY KEY,
                 data BLOB NOT NULL,
                 size INTEGER NOT NULL,
                 insertion_timestamp INTEGER NOT NULL
             )",
            (),
        ) {
            error!("Could not create table. DB Error {:?}", e);
            return None;
        }

        let (entries, size) = {
            let Ok(mut st) = database
                .prepare("SELECT key, size FROM disk_cache ORDER BY insertion_timestamp ASC")
            else {
                error!("Could not get disk data");
                return None;
            };
            let entries = st
                .query_map((), |row| Ok(DiskCacheMetadata::from(row)))
                .unwrap()
                .map(|entry| entry.unwrap())
                .collect::<VecDeque<_>>();

            let size = entries.iter().map(|entry| entry.size).sum();
            (entries, size)
        };
        let inner = DiskCacheInner {
            entries,
            size,
            db: database,
        };
        Some(Arc::new(DiskCache {
            inner: TokioMutex::new(inner),
            path: disk_cache_path,
            max_size: max_disk_cache_size,
        }))
    }

    /// Restores a cache entry from the disk if it exists.
    /// Deletes the entry from the disk cache
    #[servo_tracing::instrument(skip(self))]
    pub(crate) async fn get(&self, key: CacheKey) -> Option<Arc<TokioRwLock<Vec<CachedResource>>>> {
        let bytes = {
            // we lock the metadata before we update the sqlite database so that
            // the database and metadata are consistent when this lock is released.
            let mut inner = self.inner.lock().await;
            let (bytes, new_size) = {
                let _span = profile_traits::trace_span!("query disk cache").entered();
                let mut st = inner
                    .db
                    .prepare_cached("SELECT data FROM disk_cache WHERE key = ?")
                    .ok()?;
                let data: Vec<u8> = st
                    .query_one([key.as_ref()], |row| Ok(row.get_unwrap("data")))
                    .ok()?;

                if inner
                    .db
                    .prepare_cached("DELETE FROM disk_cache WHERE key = ?")
                    .and_then(|mut st| st.execute([key.as_ref()]))
                    .is_err()
                {
                    error!("Could not delete cached data from disk");
                    return None;
                }

                (data, self.get_disk_cache_total_size(&inner.db))
            };

            {
                // update the metadata
                let entry_index = inner
                    .entries
                    .iter()
                    .position(|metadata| metadata.key == key);
                if let Some(entry_index) = entry_index {
                    inner.entries.remove(entry_index);
                }
                if let Some(new_size) = new_size {
                    inner.size = new_size;
                } else {
                    error!("Could not get disk cache size");
                }
            }
            bytes
        };
        let _span = profile_traits::trace_span!("deserialize cache request").entered();
        let Ok(value) = postcard::from_bytes(&bytes) else {
            error!("Could not deserialize cached resource");
            return None;
        };
        let deserialized_vec_cached_response = Arc::new(TokioRwLock::new(value));

        Some(deserialized_vec_cached_response)
    }

    /// Stores a [`CacheEntry`]` to disk.
    #[servo_tracing::instrument(skip(self))]
    pub(crate) async fn store(&self, key: CacheKey, entry: CacheEntry) {
        let entry = entry.read().await;
        let data_to_serialize: Vec<&CachedResource> = entry
            .iter()
            .filter(|cached_resource| cached_resource.is_done())
            .collect();
        let Ok(data) = postcard::to_stdvec(&*data_to_serialize) else {
            error!("Could not deserialize value");
            return;
        };

        {
            let mut inner = self.inner.lock().await;
            let data_size = data.len();

            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(0);
            let result = inner
                .db
                .prepare_cached(
                    "INSERT INTO disk_cache (key, data, size, insertion_timestamp)
                     VALUES (?, ?, ?, ?)
                     ON CONFLICT (key) DO UPDATE SET
                         data = excluded.data,
                         size = excluded.size,
                         insertion_timestamp = excluded.insertion_timestamp",
                )
                .and_then(|mut st| st.execute((key.as_ref(), data, data_size, timestamp)));
            if let Err(e) = result {
                error!("Could not insert cache data. Error {}", e);
            }
            inner.entries.push_back(DiskCacheMetadata {
                key,
                size: data_size,
            });
            if let Some(new_cache_size) = self.get_disk_cache_total_size(&inner.db) {
                inner.size = new_cache_size;
            }
        }
        self.delete_until_cache_size().await;
    }

    /// Deletes data from the cache until the size is <= max_size
    #[servo_tracing::instrument(skip(self))]
    async fn delete_until_cache_size(&self) {
        let mut inner = self.inner.lock().await;
        let mut keys_to_delete = vec![];
        // TODO: Remove the metadata only after the delete succeeded. If it
        // fails, these entries stay in the database, and nothing evicts them
        // before the next start.
        while self.max_size < inner.size {
            if let Some(metadata) = inner.entries.pop_front() {
                keys_to_delete.push(metadata.key);
                inner.size -= metadata.size;
            } else {
                break;
            }
        }

        if keys_to_delete.is_empty() {
            return;
        }

        let result = inner.db.transaction().and_then(|transaction| {
            let mut st = transaction.prepare_cached("DELETE FROM disk_cache WHERE key = ?")?;
            for key in &keys_to_delete {
                st.execute([key.as_ref()])?;
            }
            drop(st);
            transaction.commit()
        });
        if result.is_err() {
            error!("Could not delete old disk cache entries");
        }
    }

    /// Queries the current disk cache size from the sql database.
    #[servo_tracing::instrument(skip(self))]
    fn get_disk_cache_total_size(&self, conn: &rusqlite::Connection) -> Option<usize> {
        let Ok(mut st) = conn.prepare_cached("SELECT SUM(size) FROM disk_cache") else {
            return None;
        };

        // According to the sqlite documentation we will return NULL on an empty table.
        let query_result = st.query_one((), |row| Ok(row.get(0).unwrap_or(0)));
        if let Err(query_result) = query_result {
            error!("Could nto get new sum size {}", query_result);
            None
        } else {
            query_result.ok()
        }
    }

    /// Clears the disk cache.
    /// Should only be called in sync context and will panic.
    #[servo_tracing::instrument(skip(self))]
    pub(crate) fn clear(&self) {
        let mut inner = self.inner.blocking_lock();
        if inner.db.execute("DELETE FROM disk_cache", ()).is_err() {
            error!("Could not clear disk cache");
        }
        inner.entries.clear();
        inner.size = 0;
    }

    #[cfg(feature = "test-util")]
    pub fn keys_in_database(&self) -> Vec<CacheKey> {
        use url::Url;

        let inner = self.inner.blocking_lock();
        let mut statement = inner.db.prepare("SELECT key FROM disk_cache").unwrap();
        statement
            .query_map((), |row| Ok(row.get_unwrap("key")))
            .unwrap()
            .flatten()
            .flat_map(|string: String| Url::parse(&string))
            .map(|url| CacheKey::from_url(ServoUrl::from_url(url)))
            .collect()
    }
}
