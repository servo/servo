/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

// Since HTMLAllCollection's WebIDL doesn't define it as inherited from HTMLCollection,
// we need a separate module for codegen.
pub(crate) use super::html::htmlallcollection::*;
