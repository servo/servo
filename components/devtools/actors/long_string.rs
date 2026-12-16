/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
use std::sync::Arc;

use malloc_size_of_derive::MallocSizeOf;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::StreamId;
use crate::actor::{Actor, ActorError, ActorRegistry, ActorScope, MemoryCategory, new_actor_name};
use crate::protocol::ClientRequest;

const INITIAL_LENGTH: usize = 500;

#[derive(MallocSizeOf)]
pub(crate) struct LongStringActor {
    name: String,
    scope: ActorScope,
    full_string: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LongStringObj {
    #[serde(rename = "type")]
    type_: String,
    actor: String,
    length: usize,
    initial: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SubstringReply {
    from: String,
    substring: String,
}

impl Actor for LongStringActor {
    fn name(&self) -> &str {
        &self.name
    }

    fn scope(&self) -> ActorScope {
        self.scope
    }

    fn memory_category(&self) -> MemoryCategory {
        MemoryCategory::Objects
    }

    fn is_client_session_actor(&self) -> bool {
        true
    }

    fn handle_message(
        &self,
        request: ClientRequest,
        _registry: &ActorRegistry,
        msg_type: &str,
        msg: &Map<String, Value>,
        _id: StreamId,
    ) -> Result<(), ActorError> {
        match msg_type {
            "substring" => {
                let start = msg.get("start").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let end = msg
                    .get("end")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(self.full_string.len() as u64) as usize;
                let substring: String = self
                    .full_string
                    .chars()
                    .skip(start)
                    .take(end - start)
                    .collect();
                let reply = SubstringReply {
                    from: self.name().into(),
                    substring,
                };
                request.reply_final(&reply)?
            },
            _ => return Err(ActorError::UnrecognizedPacketType),
        }
        Ok(())
    }
}

impl LongStringActor {
    pub fn register(registry: &ActorRegistry, scope: ActorScope, full_string: String) -> Arc<Self> {
        let name = new_actor_name::<Self>();
        let actor = Self {
            name,
            scope,
            full_string,
        };
        registry.register::<Self>(actor)
    }

    pub fn long_string_obj(&self) -> LongStringObj {
        LongStringObj {
            type_: "longString".to_string(),
            actor: self.name.clone(),
            length: self.full_string.chars().count(),
            initial: self.full_string.chars().take(INITIAL_LENGTH).collect(),
        }
    }
}
