/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! This actor holds a database of available css properties, their supported values and
//! alternative names

use std::collections::HashMap;
use std::sync::Arc;

use devtools_traits::CssDatabaseProperty;
use malloc_size_of_derive::MallocSizeOf;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::StreamId;
use crate::actor::{Actor, ActorError, ActorRegistry, ActorScope, MemoryCategory, new_actor_name};
use crate::protocol::ClientRequest;

#[derive(MallocSizeOf)]
pub(crate) struct CssPropertiesActor {
    name: String,
    scope: ActorScope,
    properties: HashMap<String, CssDatabaseProperty>,
}

#[derive(Serialize)]
struct GetCssDatabaseReply<'a> {
    from: String,
    properties: &'a HashMap<String, CssDatabaseProperty>,
}

impl Actor for CssPropertiesActor {
    fn name(&self) -> &str {
        &self.name
    }

    fn scope(&self) -> ActorScope {
        self.scope
    }

    fn memory_category(&self) -> MemoryCategory {
        MemoryCategory::Inspector
    }

    /// The css properties actor can handle the following messages:
    ///
    /// - `getCSSDatabase`: Returns a big list of every supported css property so that the
    ///   inspector can show the available options
    fn handle_message(
        &self,
        request: ClientRequest,
        _registry: &ActorRegistry,
        msg_type: &str,
        _msg: &Map<String, Value>,
        _id: StreamId,
    ) -> Result<(), ActorError> {
        match msg_type {
            "getCSSDatabase" => request.reply_final(&GetCssDatabaseReply {
                from: self.name().into(),
                properties: &self.properties,
            })?,
            _ => return Err(ActorError::UnrecognizedPacketType),
        };
        Ok(())
    }
}

impl CssPropertiesActor {
    pub fn register(
        registry: &ActorRegistry,
        scope: ActorScope,
        properties: HashMap<String, CssDatabaseProperty>,
    ) -> Arc<Self> {
        let name = new_actor_name::<Self>();
        let actor = Self {
            name,
            scope,
            properties,
        };
        registry.register::<Self>(actor)
    }
}
