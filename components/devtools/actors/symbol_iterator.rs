/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::Arc;

use malloc_size_of_derive::MallocSizeOf;

use crate::actor::{Actor, ActorRegistry, ActorScope, MemoryCategory, new_actor_name};

#[derive(MallocSizeOf)]
pub(crate) struct SymbolIteratorActor {
    name: String,
    scope: ActorScope,
}

impl SymbolIteratorActor {
    pub fn register(registry: &ActorRegistry, scope: ActorScope) -> Arc<Self> {
        let name = new_actor_name::<Self>();
        let actor = Self { name, scope };
        registry.register::<Self>(actor)
    }
}

impl Actor for SymbolIteratorActor {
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
}
