/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![expect(
    clippy::module_inception,
    reason = "The interface name is Navigation"
)]
pub(crate) use self::navigation::*;
pub(crate) mod navigateevent;
pub(crate) mod navigation;
pub(crate) mod navigationcurrententrychangeevent;
pub(crate) mod navigationdestination;
pub(crate) mod navigationhistoryentry;
pub(crate) mod navigationtransition;
