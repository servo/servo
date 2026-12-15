/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! What the client storage thread keeps for each connection.

use std::rc::Rc;

use log::debug;
use servo_base::generic_channel::GenericCallback;
use storage_traits::client_storage::connection::ToClient;

use super::origin::OriginState;
use crate::connection::DestroyReason;

/// The client storage thread's end of a connection: what it keeps for the
/// connection. The client's end is
/// [`storage_traits::client_storage::connection::ClientStorageConnection`].
///
/// Everything the thread keeps for a client belongs here, so that it is
/// released when the client goes away.
pub(super) struct ClientStorageConnection {
    pub(super) origin: Rc<OriginState>,
    pub(super) client: GenericCallback<ToClient>,
}

impl ClientStorageConnection {
    /// Releases everything kept for the connection.
    ///
    /// Nothing kept for a connection needs more than being dropped yet. Things
    /// that do, such as IndexedDB transactions that have to be rolled back when
    /// the client is gone, are released here, after the things they contain.
    pub(super) fn destroy(self, reason: DestroyReason) {
        debug!("Destroying a client storage connection ({reason:?})");
    }
}
