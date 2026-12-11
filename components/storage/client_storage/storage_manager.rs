/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! StorageManager requests on client storage connections.
//!
//! <https://storage.spec.whatwg.org/#storagemanager>

use storage_traits::client_storage::connection::{StorageManagerRequest, StorageManagerResponse};
use vedro::RegistryEngine;

use super::origin::OriginState;

/// <https://storage.spec.whatwg.org/#storagemanager>
pub(super) fn handle_storage_manager_request<E: RegistryEngine>(
    engine: &mut E,
    origin: &OriginState,
    request: StorageManagerRequest,
) -> StorageManagerResponse {
    let origin = &origin.serialized_origin;
    match request {
        StorageManagerRequest::Persisted => {
            StorageManagerResponse::Persisted(engine.persisted(origin))
        },
        StorageManagerRequest::Persist { permission_granted } => {
            StorageManagerResponse::Persist(engine.persist(origin, permission_granted))
        },
        StorageManagerRequest::Estimate => {
            StorageManagerResponse::Estimate(engine.estimate(origin))
        },
    }
}
