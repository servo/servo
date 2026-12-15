/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::Arc;

use malloc_size_of_derive::MallocSizeOf;

use crate::actor::{Actor, ActorRegistry, ActorScope, MemoryCategory, new_actor_name};

/// Referenced by `ThreadActor` when replying to `interupt` messages.
/// <https://searchfox.org/firefox-main/source/devtools/server/actors/thread.js#1699>
#[derive(MallocSizeOf)]
pub(crate) struct PauseActor {
    name: String,
    scope: ActorScope,
}

impl Actor for PauseActor {
    fn name(&self) -> &str {
        &self.name
    }

    fn scope(&self) -> ActorScope {
        self.scope
    }

    fn memory_category(&self) -> MemoryCategory {
        MemoryCategory::Debugger
    }

    fn is_client_session_actor(&self) -> bool {
        true
    }
}

impl PauseActor {
    pub fn register(registry: &ActorRegistry, scope: ActorScope) -> Arc<Self> {
        let name = new_actor_name::<Self>();
        let actor = Self { name, scope };
        registry.register::<Self>(actor)
    }
}
