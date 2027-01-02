/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Liberally derived from the [Firefox JS implementation](https://searchfox.org/firefox-main/source/devtools/server/actors/webconsole.js).
//! Mediates interaction between the remote web console and equivalent functionality (object
//! inspection, JS evaluation, autocompletion) in Servo.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use atomic_refcell::AtomicRefCell;
use devtools_traits::{
    ConsoleMessage, ConsoleMessageFields, DebuggerValue, DevtoolScriptControlMsg,
    GetEnvironmentRequest, PageError, StackFrame, get_time_stamp,
};
use embedder_traits::ConsoleLogLevel;
use malloc_size_of::{MallocShallowSizeOf, MallocSizeOf, MallocSizeOfOps};
use malloc_size_of_derive::MallocSizeOf;
use serde::Serialize;
use serde_json::{self, Map, Value};
use servo_base::generic_channel::{self, GenericSender, channel};
use servo_base::id::{PipelineId, TEST_PIPELINE_ID};
use uuid::Uuid;

use crate::actor::{Actor, ActorError, ActorRegistry, ActorScope, MemoryCategory};
use crate::actors::browsing_context::BrowsingContextActor;
use crate::actors::environment::EnvironmentActor;
use crate::actors::worker::WorkerTargetActor;
use crate::protocol::{ClientRequest, DevtoolsConnection, JsonPacketStream};
use crate::resource::{ResourceArrayType, ResourceAvailable};
use crate::{EmptyReplyMsg, StreamId, UniqueId, console_table_items, debugger_value_to_json};

/// Port of the `message.level === "table"` branch of Firefox's
/// `prepareConsoleMessageForRemote`:
/// <https://searchfox.org/firefox-main/source/devtools/server/actors/resources/console-messages.js>
///
/// - `arguments[0].ownProperties` holds the table rows (with one level of sub-properties),
/// - `arguments[0].preview` is set to null,
/// - only the first two arguments (data, columns) are sent.
fn console_table_arguments(
    registry: &ActorRegistry,
    scope: ActorScope,
    arguments: Vec<DebuggerValue>,
) -> Vec<Value> {
    let table_items = arguments
        .first()
        .and_then(|data| console_table_items(registry, scope, data, true));

    // "Only return the 2 first params."
    let mut grips: Vec<Value> = arguments
        .into_iter()
        .take(2)
        .map(|argument| debugger_value_to_json(registry, scope, argument))
        .collect();

    if let (Some(items), Some(grip)) = (
        table_items,
        grips.first_mut().and_then(Value::as_object_mut),
    ) {
        grip.insert("ownProperties".to_owned(), Value::Object(items));
        grip.insert("preview".to_owned(), Value::Null);
    }

    grips
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DevtoolsConsoleMessage {
    #[serde(flatten)]
    fields: ConsoleMessageFields,
    arguments: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stacktrace: Option<Vec<StackFrame>>,
    // Not implemented in Servo
    // inner_window_id
    // source_id
}

impl DevtoolsConsoleMessage {
    pub(crate) fn new(
        message: ConsoleMessage,
        registry: &ActorRegistry,
        scope: ActorScope,
    ) -> Self {
        if matches!(message.fields.level, ConsoleLogLevel::Table) {
            Self {
                fields: message.fields,
                arguments: console_table_arguments(registry, scope, message.arguments),
                stacktrace: message.stacktrace,
            }
        } else {
            Self {
                fields: message.fields,
                arguments: message
                    .arguments
                    .into_iter()
                    .map(|argument| debugger_value_to_json(registry, scope, argument))
                    .collect(),
                stacktrace: message.stacktrace,
            }
        }
    }
}

#[derive(Clone, Serialize, MallocSizeOf)]
#[serde(rename_all = "camelCase")]
struct DevtoolsPageError {
    #[serde(flatten)]
    page_error: PageError,
    category: String,
    error: bool,
    warning: bool,
    info: bool,
    private: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stacktrace: Option<Vec<StackFrame>>,
    // Not implemented in Servo
    // inner_window_id
    // source_id
    // has_exception
    // exception
}

impl From<PageError> for DevtoolsPageError {
    fn from(page_error: PageError) -> Self {
        Self {
            page_error,
            category: "script".to_string(),
            error: true,
            warning: false,
            info: false,
            private: false,
            stacktrace: None,
        }
    }
}
#[derive(Clone, Serialize, MallocSizeOf)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageErrorWrapper {
    page_error: DevtoolsPageError,
}

impl From<PageError> for PageErrorWrapper {
    fn from(page_error: PageError) -> Self {
        Self {
            page_error: page_error.into(),
        }
    }
}

#[derive(Clone)]
pub(crate) enum CachedConsoleResource {
    ConsoleMessage(ConsoleMessage),
    PageError(PageErrorWrapper),
}

impl MallocSizeOf for CachedConsoleResource {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        match self {
            CachedConsoleResource::ConsoleMessage(message) => {
                message.fields.size_of(ops) +
                    message.arguments.size_of(ops) +
                    message.stacktrace.size_of(ops)
            },
            CachedConsoleResource::PageError(page_error) => page_error.size_of(ops),
        }
    }
}

impl CachedConsoleResource {
    pub fn resource_type(&self) -> &'static str {
        match self {
            CachedConsoleResource::ConsoleMessage(_) => "console-message",
            CachedConsoleResource::PageError(_) => "error-message",
        }
    }

    fn to_console_resource(&self, registry: &ActorRegistry, scope: ActorScope) -> ConsoleResource {
        match self {
            CachedConsoleResource::ConsoleMessage(message) => ConsoleResource::ConsoleMessage(
                DevtoolsConsoleMessage::new(message.clone(), registry, scope),
            ),
            CachedConsoleResource::PageError(page_error) => {
                ConsoleResource::PageError(page_error.clone())
            },
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
pub(crate) enum ConsoleResource {
    ConsoleMessage(DevtoolsConsoleMessage),
    PageError(PageErrorWrapper),
}

#[derive(Serialize)]
pub struct ConsoleClearMessage {
    pub level: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AutocompleteReply {
    from: String,
    matches: Vec<String>,
    match_prop: String,
    is_element_access: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EvaluateJSReply {
    from: String,
    input: String,
    result: Value,
    timestamp: u64,
    exception: Value,
    exception_message: Option<String>,
    has_exception: bool,
    helper_result: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EvaluateJSEvent {
    from: String,
    #[serde(rename = "type")]
    type_: String,
    input: String,
    result: Value,
    timestamp: u64,
    #[serde(rename = "resultID")]
    result_id: String,
    exception: Value,
    exception_message: Option<String>,
    has_exception: bool,
    helper_result: Value,
}

#[derive(Serialize)]
struct EvaluateJSAsyncReply {
    from: String,
    #[serde(rename = "resultID")]
    result_id: String,
}

#[derive(Serialize)]
struct SetPreferencesReply {
    from: String,
    updated: Vec<String>,
}

#[derive(MallocSizeOf)]
pub(crate) enum Root {
    BrowsingContext(String),
    DedicatedWorker(String),
}

pub(crate) struct ConsoleActor {
    name: String,
    scope: ActorScope,
    root: Root,
    cached_events: AtomicRefCell<HashMap<UniqueId, Vec<CachedConsoleResource>>>,
    /// Used to control whether to send resource array messages from
    /// `handle_console_resource`. It starts being false, and it only gets
    /// activated after the client requests `console-message` or `error-message`
    /// resources for the first time. Otherwise we would be sending messages
    /// before the client is ready to receive them.
    client_ready_to_receive_messages: AtomicBool,
}

impl MallocSizeOf for ConsoleActor {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.name.size_of(ops) +
            self.scope.size_of(ops) +
            self.root.size_of(ops) +
            self.cached_events.borrow().shallow_size_of(ops) +
            self.client_ready_to_receive_messages.size_of(ops)
    }
}

impl ConsoleActor {
    pub fn register(
        registry: &ActorRegistry,
        scope: ActorScope,
        name: String,
        root: Root,
    ) -> Arc<Self> {
        let actor = Self {
            name,
            scope,
            root,
            cached_events: Default::default(),
            client_ready_to_receive_messages: false.into(),
        };
        registry.register::<Self>(actor)
    }

    fn script_chan(&self, registry: &ActorRegistry) -> GenericSender<DevtoolScriptControlMsg> {
        match &self.root {
            Root::BrowsingContext(browsing_context_name) => registry
                .find::<BrowsingContextActor>(browsing_context_name)
                .script_chan(),
            Root::DedicatedWorker(worker_name) => registry
                .find::<WorkerTargetActor>(worker_name)
                .script_sender
                .clone(),
        }
    }

    fn current_unique_id(&self, registry: &ActorRegistry) -> UniqueId {
        match &self.root {
            Root::BrowsingContext(browsing_context_name) => UniqueId::Pipeline(
                registry
                    .find::<BrowsingContextActor>(browsing_context_name)
                    .pipeline_id(),
            ),
            Root::DedicatedWorker(worker_name) => {
                UniqueId::Worker(registry.find::<WorkerTargetActor>(worker_name).worker_id)
            },
        }
    }

    fn pipeline_id(&self, registry: &ActorRegistry) -> PipelineId {
        // FIXME: Redesign messages so we don't have to fake pipeline ids when communicating with workers.
        match self.current_unique_id(registry) {
            UniqueId::Pipeline(p) => p,
            UniqueId::Worker(_) => TEST_PIPELINE_ID,
        }
    }

    fn evaluate_js(
        &self,
        registry: &ActorRegistry,
        msg: &Map<String, Value>,
    ) -> Result<EvaluateJSReply, ()> {
        let input = msg.get("text").unwrap().as_str().unwrap().to_owned();
        let eager = msg.get("eager").and_then(|v| v.as_bool()).unwrap_or(false);
        let frame_actor_id = msg
            .get("frameActor")
            .and_then(|v| v.as_str())
            .map(String::from);

        let (chan, port) = generic_channel::channel().unwrap();
        self.script_chan(registry)
            .send(DevtoolScriptControlMsg::Eval(
                input.clone(),
                self.pipeline_id(registry),
                frame_actor_id,
                eager,
                chan,
            ))
            .unwrap();

        let eval_result = port.recv().map_err(|_| ())?;
        let eval_scope = match self.current_unique_id(registry) {
            UniqueId::Pipeline(pipeline_id) => ActorScope::Pipeline(pipeline_id),
            UniqueId::Worker(worker_id) => ActorScope::Worker(worker_id),
        };
        let has_exception = eval_result.has_exception;
        let (result, exception) = if has_exception {
            (
                Value::Null,
                debugger_value_to_json(registry, eval_scope, eval_result.value),
            )
        } else {
            (
                debugger_value_to_json(registry, eval_scope, eval_result.value),
                Value::Null,
            )
        };
        let reply = EvaluateJSReply {
            from: self.name().into(),
            input,
            result,
            timestamp: get_time_stamp(),
            exception,
            exception_message: eval_result.exception_message,
            has_exception,
            helper_result: Value::Null,
        };
        Ok(reply)
    }

    pub(crate) fn handle_console_resource<'a>(
        &self,
        resource: CachedConsoleResource,
        id: UniqueId,
        registry: &ActorRegistry,
        connections: impl Iterator<Item = &'a mut DevtoolsConnection>,
    ) {
        self.cached_events
            .borrow_mut()
            .entry(id.clone())
            .or_default()
            .push(resource.clone());
        if !self
            .client_ready_to_receive_messages
            .load(Ordering::Relaxed)
        {
            return;
        }
        if id != self.current_unique_id(registry) {
            return;
        }
        let Root::BrowsingContext(browsing_context_name) = &self.root else {
            return;
        };
        let mut connections = connections.peekable();
        if connections.peek().is_none() {
            return;
        }
        let scope = match id {
            UniqueId::Pipeline(pipeline_id) => ActorScope::Pipeline(pipeline_id),
            UniqueId::Worker(worker_id) => ActorScope::Worker(worker_id),
        };
        let resource_type = resource.resource_type().to_owned();
        let console_resource = resource.to_console_resource(registry, scope);
        let browsing_context_actor = registry.find::<BrowsingContextActor>(browsing_context_name);
        for stream in connections {
            browsing_context_actor.resource_array(
                console_resource.clone(),
                resource_type.clone(),
                ResourceArrayType::Available,
                stream,
            );
        }
    }

    pub(crate) fn send_clear_message(
        &self,
        id: UniqueId,
        registry: &ActorRegistry,
        stream: &mut DevtoolsConnection,
    ) {
        if id == self.current_unique_id(registry) &&
            let Root::BrowsingContext(browsing_context_name) = &self.root
        {
            registry
                .find::<BrowsingContextActor>(browsing_context_name)
                .resource_array(
                    ConsoleClearMessage {
                        level: "clear".to_owned(),
                    },
                    "console-message".into(),
                    ResourceArrayType::Available,
                    stream,
                )
        };
    }

    pub(crate) fn get_cached_messages(
        &self,
        registry: &ActorRegistry,
        resource: &str,
    ) -> Vec<ConsoleResource> {
        let id = self.current_unique_id(registry);
        let scope = match id {
            UniqueId::Pipeline(pipeline_id) => ActorScope::Pipeline(pipeline_id),
            UniqueId::Worker(worker_id) => ActorScope::Worker(worker_id),
        };
        let cached_events = self.cached_events.borrow();
        let Some(events) = cached_events.get(&id) else {
            return vec![];
        };
        events
            .iter()
            .filter(|event| event.resource_type() == resource)
            .map(|event| event.to_console_resource(registry, scope))
            .collect()
    }

    pub(crate) fn received_first_message_from_client(&self) {
        self.client_ready_to_receive_messages
            .store(true, Ordering::Relaxed);
    }

    pub(crate) fn remove_cached_events(&self, id: &UniqueId) {
        self.cached_events.borrow_mut().remove(id);
    }

    /// Matching function with conditional case-sensitivity as per:
    /// <https://searchfox.org/firefox-main/rev/7fa9b602777418732e08b26d1ef6c9945c4bbd72/devtools/shared/webconsole/js-property-provider.js#617-622>
    pub(crate) fn autocomplete_match(prefix: &str, identifier: &str) -> bool {
        let is_insensitive = prefix.chars().next().is_some_and(|c| c.is_lowercase());
        if is_insensitive {
            identifier
                .to_lowercase()
                .starts_with(&prefix.to_lowercase())
        } else {
            identifier.starts_with(prefix)
        }
    }
}

impl Actor for ConsoleActor {
    fn name(&self) -> &str {
        &self.name
    }

    fn scope(&self) -> ActorScope {
        self.scope
    }

    fn memory_category(&self) -> MemoryCategory {
        MemoryCategory::Console
    }

    fn cleanup_after_last_client_exit(&self) {
        self.client_ready_to_receive_messages
            .store(false, Ordering::Relaxed);
    }

    fn collect_extra_memory_reports(
        &self,
        ops: &mut MallocSizeOfOps,
        add: &mut dyn FnMut(ActorScope, MemoryCategory, usize),
    ) {
        for (id, events) in self.cached_events.borrow().iter() {
            let scope = match id {
                UniqueId::Pipeline(pipeline_id) => ActorScope::Pipeline(*pipeline_id),
                UniqueId::Worker(worker_id) => ActorScope::Worker(*worker_id),
            };
            add(
                scope,
                MemoryCategory::Console,
                id.size_of(ops) + events.size_of(ops),
            );
        }
    }

    fn handle_message(
        &self,
        request: ClientRequest,
        registry: &ActorRegistry,
        msg_type: &str,
        msg: &Map<String, Value>,
        _id: StreamId,
    ) -> Result<(), ActorError> {
        match msg_type {
            "clearMessagesCacheAsync" => {
                self.cached_events
                    .borrow_mut()
                    .remove(&self.current_unique_id(registry));
                let msg = EmptyReplyMsg {
                    from: self.name().into(),
                };
                request.reply_final(&msg)?
            },

            "autocomplete" => {
                let Some((tx, rx)) = channel() else {
                    return Err(ActorError::Internal);
                };

                let env_request = if let Some(frame_actor) = msg
                    .get("frameActor")
                    .and_then(|v| v.as_str())
                    .map(String::from)
                {
                    GetEnvironmentRequest::Frame(frame_actor)
                } else {
                    GetEnvironmentRequest::Global(self.pipeline_id(registry))
                };

                self.script_chan(registry)
                    .send(DevtoolScriptControlMsg::GetEnvironment(env_request, tx))
                    .map_err(|_| ActorError::Internal)?;

                let environment_name = rx.recv().map_err(|_| ActorError::Internal)?;
                let environment_actor = registry.find::<EnvironmentActor>(&environment_name);

                let prompt = msg
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(String::from)
                    .ok_or(ActorError::Internal)?;

                let identifiers = environment_actor.search_identifiers_recursive(registry, &prompt);

                let matches: Vec<String> = identifiers
                    .into_iter()
                    .filter(|name| ConsoleActor::autocomplete_match(&prompt, name))
                    .collect();

                let msg = if matches.is_empty() {
                    AutocompleteReply {
                        from: self.name().into(),
                        matches: vec![],
                        match_prop: String::new(),
                        is_element_access: false,
                    }
                } else {
                    AutocompleteReply {
                        from: self.name().into(),
                        matches,
                        match_prop: prompt,
                        is_element_access: false,
                    }
                };
                request.reply_final(&msg)?
            },

            "evaluateJS" => {
                let msg = self.evaluate_js(registry, msg);
                request.reply_final(&msg)?
            },

            "evaluateJSAsync" => {
                let result_id = Uuid::new_v4().to_string();
                let early_reply = EvaluateJSAsyncReply {
                    from: self.name().into(),
                    result_id: result_id.clone(),
                };
                // Emit an eager reply so that the client starts listening
                // for an async event with the resultID
                let mut stream = request.reply(&early_reply)?;

                let reply = self.evaluate_js(registry, msg).unwrap();
                let msg = EvaluateJSEvent {
                    from: self.name().into(),
                    type_: "evaluationResult".to_owned(),
                    input: reply.input,
                    result: reply.result,
                    timestamp: reply.timestamp,
                    result_id,
                    exception: reply.exception,
                    exception_message: reply.exception_message,
                    has_exception: reply.has_exception,
                    helper_result: reply.helper_result,
                };
                // Send the data from evaluateJS along with a resultID
                stream.write_json_packet(&msg)?
            },

            "setPreferences" => {
                let msg = SetPreferencesReply {
                    from: self.name().into(),
                    updated: vec![],
                };
                request.reply_final(&msg)?
            },

            // NOTE: Do not handle `startListeners`, it is a legacy API.
            // Instead, enable the resource in `WatcherActor::supported_resources`
            // and handle the messages there.
            _ => return Err(ActorError::UnrecognizedPacketType),
        };
        Ok(())
    }
}
