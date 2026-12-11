/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The state the client storage thread shares between all connections of a
//! storage key.

use storage_traits::client_storage::StorageKey;

/// State shared by all connections with the same storage key.
///
/// It is created with the first connection for a storage key and dropped with
/// the last one, so it lives exactly as long as some client of that storage
/// key does.
pub(super) struct OriginState {
    pub(super) storage_key: StorageKey,
    /// The storage key's origin, serialized the way the registry uses it.
    pub(super) serialized_origin: String,
}
