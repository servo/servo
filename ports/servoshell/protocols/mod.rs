/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use ::servo::protocol_handler::ProtocolRegistry;

mod resource;
mod servo;
mod urlinfo;

/// Creates a [`ProtocolRegistry`] with all of servoshell's custom protocol handlers.
pub(crate) fn protocol_registry() -> ProtocolRegistry {
    let mut registry = ProtocolRegistry::default();
    let _ = registry.register("urlinfo", urlinfo::UrlInfoProtocolHander::default());
    let _ = registry.register("servo", servo::ServoProtocolHandler::default());
    let _ = registry.register("resource", resource::ResourceProtocolHandler::default());
    registry
}
