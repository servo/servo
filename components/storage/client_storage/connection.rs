/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! What the client storage thread keeps for each connection.

use std::rc::Rc;

use servo_base::generic_channel::GenericCallback;
use storage_traits::client_storage::connection::ToClient;

use super::origin::OriginState;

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
