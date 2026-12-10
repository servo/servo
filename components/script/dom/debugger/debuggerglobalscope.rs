/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![cfg_attr(crown, allow(crown::jscontext_first_arg))]

use std::cell::RefCell;
use std::collections::HashSet;

use devtools_traits::{
    BlackboxCoverage, DebuggerValue, DevtoolScriptControlMsg, EvaluateJSReply,
    GetEnvironmentRequest, ScriptToDevtoolsControlMsg, SourceInfo,
};
use dom_struct::dom_struct;
use embedder_traits::ScriptToEmbedderChan;
use embedder_traits::resources::{self, Resource};
use js::context::JSContext;
use js::rust::HandleValue;
use js::rust::wrappers2::JS_DefineDebuggerObject;
use net_traits::ResourceThreads;
use profile_traits::{mem, time};
use script_bindings::callback::{RootedCallback, TracedCallback};
use script_bindings::cell::DomRefCell;
use script_bindings::interfaces::HasOrigin;
use script_bindings::reflector::DomObject;
use servo_base::generic_channel::{GenericCallback, GenericSender, channel};
use servo_base::id::{Index, PipelineId, PipelineNamespaceId, WorkerId};
use servo_constellation_traits::ScriptToConstellationSender;
use servo_url::{ImmutableOrigin, MutableOrigin, ServoUrl};
use storage_traits::StorageThreads;

use crate::dom::bindings::callback::ExceptionHandling;
use crate::dom::bindings::codegen::Bindings::DebuggerGetEnvironmentEventBinding::EnvironmentInfo;
use crate::dom::bindings::codegen::Bindings::DebuggerGlobalScopeBinding;
use crate::dom::bindings::codegen::Bindings::DebuggerGlobalScopeBinding::GetFunctionParameterNames;
use crate::dom::bindings::codegen::Bindings::DebuggerInterruptEventBinding::{
    FrameInfo, FrameOffset, PauseReason,
};
use crate::dom::bindings::codegen::GenericBindings::DebuggerEvalEventBinding::EvalResult;
use crate::dom::bindings::codegen::GenericBindings::DebuggerGetPossibleBreakpointsEventBinding::RecommendedBreakpointLocation;
use crate::dom::bindings::codegen::GenericBindings::DebuggerGlobalScopeBinding::{
    DebuggerGlobalScopeMethods, NotifyNewSource, PipelineIdInit,
};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::bindings::utils::define_all_exposed_interfaces;
use crate::dom::debugger::debuggerblackboxevent::DebuggerBlackboxEvent;
use crate::dom::debugger::debuggerclearbreakpointevent::DebuggerClearBreakpointEvent;
use crate::dom::debugger::debuggerframeevent::DebuggerFrameEvent;
use crate::dom::debugger::debuggergetenvironmentevent::DebuggerGetEnvironmentEvent;
use crate::dom::debugger::debuggerinterruptevent::DebuggerInterruptEvent;
use crate::dom::debugger::debuggerresumeevent::DebuggerResumeEvent;
use crate::dom::debugger::debuggersetbreakpointevent::DebuggerSetBreakpointEvent;
use crate::dom::debugger::debuggerunblackboxevent::DebuggerUnblackboxEvent;
use crate::dom::globalscope::GlobalScope;
use crate::dom::types::{
    DebuggerAddDebuggeeEvent, DebuggerEvalEvent, DebuggerGetPossibleBreakpointsEvent, Event,
};
#[cfg(feature = "webgpu")]
use crate::dom::webgpu::identityhub::IdentityHub;
use crate::event_loop::script_thread::with_script_thread;
use crate::realms::enter_auto_realm;
use crate::runtime::script_runtime::IntroductionType;

#[dom_struct]
/// Global scope for interacting with the devtools Debugger API.
///
/// <https://firefox-source-docs.mozilla.org/js/Debugger/>
pub(crate) struct DebuggerGlobalScope {
    global_scope: GlobalScope,
    #[no_trace]
    devtools_to_script_sender: GenericSender<DevtoolScriptControlMsg>,
    #[no_trace]
    get_possible_breakpoints_result_sender:
        RefCell<Option<GenericSender<Vec<devtools_traits::RecommendedBreakpointLocation>>>>,
    #[no_trace]
    eval_result_sender: RefCell<Option<GenericSender<EvaluateJSReply>>>,
    #[no_trace]
    get_list_frame_result_sender: RefCell<Option<GenericSender<Vec<String>>>>,
    #[no_trace]
    get_environment_result_sender: RefCell<Option<GenericSender<String>>>,
    /// Callback registered by debugger.js that returns the parameter names of a debuggee function.
    get_function_parameter_names: DomRefCell<Option<TracedCallback<GetFunctionParameterNames>>>,
    #[no_trace]
    pipeline_id: PipelineId,
    #[no_trace]
    origin: MutableOrigin,
}

impl DebuggerGlobalScope {
    /// Create a new heap-allocated `DebuggerGlobalScope`.
    ///
    /// `debugger_pipeline_id` is the pipeline id to use when creating the debugger’s [`GlobalScope`]:
    /// - in normal script threads, it should be set to `PipelineId::new()`, because those threads can generate
    ///   pipeline ids, and they may contain debuggees from more than one pipeline
    /// - in web worker threads, it should be set to the pipeline id of the page that created the thread, because
    ///   those threads can’t generate pipeline ids, and they only contain one debuggee from one pipeline
    #[expect(unsafe_code, clippy::too_many_arguments)]
    fn new(
        debugger_pipeline_id: PipelineId,
        script_to_devtools_sender: Option<GenericCallback<ScriptToDevtoolsControlMsg>>,
        devtools_to_script_sender: GenericSender<DevtoolScriptControlMsg>,
        mem_profiler_chan: mem::ProfilerChan,
        time_profiler_chan: time::ProfilerChan,
        script_to_constellation_sender: ScriptToConstellationSender,
        script_to_embedder_chan: ScriptToEmbedderChan,
        resource_threads: ResourceThreads,
        storage_threads: StorageThreads,
        #[cfg(feature = "webgpu")] gpu_id_hub: std::sync::Arc<IdentityHub>,
        cx: &mut JSContext,
    ) -> DomRoot<Self> {
        let global = Box::new(Self {
            global_scope: GlobalScope::new_inherited(
                script_to_devtools_sender,
                mem_profiler_chan,
                time_profiler_chan,
                script_to_constellation_sender,
                script_to_embedder_chan,
                resource_threads,
                storage_threads,
                ServoUrl::parse_with_base(None, "about:internal/debugger")
                    .expect("Guaranteed by argument"),
                None,
                #[cfg(feature = "webgpu")]
                gpu_id_hub,
                None,
                HashSet::new(),
                false,
            ),
            devtools_to_script_sender,
            get_possible_breakpoints_result_sender: RefCell::new(None),
            get_list_frame_result_sender: RefCell::new(None),
            get_environment_result_sender: RefCell::new(None),
            get_function_parameter_names: Default::default(),
            eval_result_sender: RefCell::new(None),
            pipeline_id: debugger_pipeline_id,
            origin: MutableOrigin::new(ImmutableOrigin::new_opaque()),
        });
        let global =
            DebuggerGlobalScopeBinding::Wrap::<crate::DomTypeHolder>(cx, &global.origin(), global);

        let mut realm = enter_auto_realm(cx, &*global);
        let mut realm = realm.current_realm();
        define_all_exposed_interfaces(&mut realm, global.upcast());
        assert!(unsafe {
            // Invariants: `obj` must be a handle to a JS global object.
            JS_DefineDebuggerObject(&mut realm, global.global_scope.reflector().get_jsobject())
        });

        global
    }

    /// Create a new heap-allocated `DebuggerGlobalScope` if the devtools_to_script_sender is not None.
    /// Otherwise return None.
    ///
    /// `debugger_pipeline_id` is the pipeline id to use when creating the debugger’s [`GlobalScope`]:
    /// - in normal script threads, it should be set to `PipelineId::new()`, because those threads can generate
    ///   pipeline ids, and they may contain debuggees from more than one pipeline
    /// - in web worker threads, it should be set to the pipeline id of the page that created the thread, because
    ///   those threads can’t generate pipeline ids, and they only contain one debuggee from one pipeline
    #[expect(clippy::too_many_arguments)]
    pub(crate) fn new_if_needed(
        cx: &mut JSContext,
        debugger_pipeline_id: PipelineId,
        script_to_devtools_sender: &Option<GenericCallback<ScriptToDevtoolsControlMsg>>,
        devtools_to_script_sender: &Option<GenericSender<DevtoolScriptControlMsg>>,
        mem_profiler_chan: &mem::ProfilerChan,
        time_profiler_chan: &time::ProfilerChan,
        script_to_constellation_sender: &ScriptToConstellationSender,
        script_to_embedder_chan: &ScriptToEmbedderChan,
        resource_threads: &ResourceThreads,
        storage_threads: &StorageThreads,
        #[cfg(feature = "webgpu")] gpu_id_hub: &std::sync::Arc<IdentityHub>,
    ) -> Option<DomRoot<Self>> {
        if let Some(devtools_to_script_sender) = devtools_to_script_sender {
            let debugger_global = Self::new(
                debugger_pipeline_id,
                script_to_devtools_sender.clone(),
                devtools_to_script_sender.clone(),
                mem_profiler_chan.clone(),
                time_profiler_chan.clone(),
                script_to_constellation_sender.clone(),
                script_to_embedder_chan.clone(),
                resource_threads.clone(),
                storage_threads.clone(),
                #[cfg(feature = "webgpu")]
                gpu_id_hub.clone(),
                cx,
            );
            debugger_global.execute(cx);
            Some(debugger_global)
        } else {
            None
        }
    }

    pub(crate) fn origin(&self) -> MutableOrigin {
        self.origin.clone()
    }

    pub(crate) fn as_global_scope(&self) -> &GlobalScope {
        self.upcast::<GlobalScope>()
    }

    pub(crate) fn execute(&self, cx: &mut JSContext) {
        let mut realm = enter_auto_realm(cx, self);
        let cx = &mut realm.current_realm();

        let bytes = resources::read_bytes(Resource::DebuggerJS);
        let _ = self.global_scope.evaluate_js_on_global(
            cx,
            str::from_utf8(bytes.as_ref())
                .expect("Should have DebuggerJS resource")
                .into(),
            "",
            None,
            None,
        );
    }

    pub(crate) fn fire_add_debuggee(
        &self,
        cx: &mut JSContext,
        debuggee_global: &GlobalScope,
        debuggee_pipeline_id: PipelineId,
        debuggee_worker_id: Option<WorkerId>,
    ) {
        let mut realm = enter_auto_realm(cx, self);
        let cx = &mut realm;
        let debuggee_pipeline_id =
            crate::dom::pipelineid::PipelineId::new(cx, self.upcast(), debuggee_pipeline_id);
        let event = DomRoot::upcast::<Event>(DebuggerAddDebuggeeEvent::new(
            cx,
            self.upcast(),
            debuggee_global,
            &debuggee_pipeline_id,
            debuggee_worker_id.map(|id| id.to_string().into()),
        ));
        assert!(
            event.fire(cx, self.upcast()),
            "Guaranteed by DebuggerAddDebuggeeEvent::new"
        );
    }

    #[expect(clippy::too_many_arguments)]
    pub(crate) fn fire_eval(
        &self,
        cx: &mut JSContext,
        code: DOMString,
        debuggee_pipeline_id: PipelineId,
        debuggee_worker_id: Option<WorkerId>,
        frame_actor_id: Option<String>,
        eager: bool,
        result_sender: GenericSender<EvaluateJSReply>,
    ) {
        assert!(
            self.eval_result_sender
                .replace(Some(result_sender))
                .is_none()
        );
        let mut realm = enter_auto_realm(cx, self);
        let cx = &mut realm;
        let debuggee_pipeline_id =
            crate::dom::pipelineid::PipelineId::new(cx, self.upcast(), debuggee_pipeline_id);
        let event = DomRoot::upcast::<Event>(DebuggerEvalEvent::new(
            cx,
            self.upcast(),
            code,
            &debuggee_pipeline_id,
            debuggee_worker_id.map(|id| id.to_string().into()),
            frame_actor_id.map(|id| id.into()),
            eager,
        ));
        assert!(
            event.fire(cx, self.upcast()),
            "Guaranteed by DebuggerEvalEvent::new"
        );
    }

    pub(crate) fn fire_get_possible_breakpoints(
        &self,
        cx: &mut JSContext,
        spidermonkey_id: u32,
        result_sender: GenericSender<Vec<devtools_traits::RecommendedBreakpointLocation>>,
    ) {
        assert!(
            self.get_possible_breakpoints_result_sender
                .replace(Some(result_sender))
                .is_none()
        );
        let mut realm = enter_auto_realm(cx, self);
        let cx = &mut realm.current_realm();
        let event = DomRoot::upcast::<Event>(DebuggerGetPossibleBreakpointsEvent::new(
            cx,
            self.upcast(),
            spidermonkey_id,
        ));
        assert!(
            event.fire(cx, self.upcast()),
            "Guaranteed by DebuggerGetPossibleBreakpointsEvent::new"
        );
    }

    pub(crate) fn fire_set_breakpoint(
        &self,
        cx: &mut JSContext,
        spidermonkey_id: u32,
        script_id: u32,
        offset: u32,
    ) {
        let event = DomRoot::upcast::<Event>(DebuggerSetBreakpointEvent::new(
            cx,
            self.upcast(),
            spidermonkey_id,
            script_id,
            offset,
        ));
        assert!(
            event.fire(cx, self.upcast()),
            "Guaranteed by DebuggerSetBreakpointEvent::new"
        );
    }

    pub(crate) fn fire_interrupt(&self, cx: &mut js::context::JSContext) {
        let event = DomRoot::upcast::<Event>(DebuggerInterruptEvent::new(cx, self.upcast()));
        assert!(
            event.fire(cx, self.upcast()),
            "Guaranteed by DebuggerInterruptEvent::new"
        );
    }

    pub(crate) fn fire_list_frames(
        &self,
        cx: &mut js::context::JSContext,
        pipeline_id: PipelineId,
        start: u32,
        count: u32,
        result_sender: GenericSender<Vec<String>>,
    ) {
        assert!(
            self.get_list_frame_result_sender
                .replace(Some(result_sender))
                .is_none()
        );
        let mut realm = enter_auto_realm(cx, self);
        let cx = &mut realm.current_realm();
        let pipeline_id = crate::dom::pipelineid::PipelineId::new(cx, self.upcast(), pipeline_id);
        let event = DomRoot::upcast::<Event>(DebuggerFrameEvent::new(
            cx,
            self.upcast(),
            &pipeline_id,
            start,
            count,
        ));
        assert!(
            event.fire(cx, self.upcast()),
            "Guaranteed by DebuggerFrameEvent::new"
        );
    }

    pub(crate) fn fire_get_environment(
        &self,
        cx: &mut JSContext,
        request: GetEnvironmentRequest,
        result_sender: GenericSender<String>,
    ) {
        assert!(
            self.get_environment_result_sender
                .replace(Some(result_sender))
                .is_none()
        );
        let mut realm = enter_auto_realm(cx, self);
        let cx = &mut realm.current_realm();

        let event = DomRoot::upcast::<Event>(DebuggerGetEnvironmentEvent::new(cx, self, request));
        assert!(
            event.fire(cx, self.upcast()),
            "Guaranteed by DebuggerGetEnvironmentEvent::new"
        );
    }

    pub(crate) fn fire_resume(
        &self,
        cx: &mut JSContext,
        resume_limit_type: Option<String>,
        frame_actor_id: Option<String>,
    ) {
        let event = DomRoot::upcast::<Event>(DebuggerResumeEvent::new(
            cx,
            self.upcast(),
            resume_limit_type.map(DOMString::from),
            frame_actor_id.map(DOMString::from),
        ));
        assert!(
            event.fire(cx, self.upcast()),
            "Guaranteed by DebuggerResumeEvent::new"
        );
    }

    pub(crate) fn fire_clear_breakpoint(
        &self,
        cx: &mut JSContext,
        spidermonkey_id: u32,
        script_id: u32,
        offset: u32,
    ) {
        let event = DomRoot::upcast::<Event>(DebuggerClearBreakpointEvent::new(
            cx,
            self.upcast(),
            spidermonkey_id,
            script_id,
            offset,
        ));
        assert!(
            event.fire(cx, self.upcast()),
            "Guaranteed by DebuggerClearBreakpointEvent::new"
        );
    }

    pub(crate) fn fire_blackbox(
        &self,
        cx: &mut JSContext,
        spidermonkey_id: u32,
        coverage: BlackboxCoverage,
    ) {
        let event = DomRoot::upcast::<Event>(DebuggerBlackboxEvent::new(
            cx,
            self.upcast(),
            spidermonkey_id,
            coverage,
        ));
        assert!(
            event.fire(cx, self.upcast()),
            "Guaranteed by DebuggerBlackboxEvent::new"
        );
    }

    pub(crate) fn fire_unblackbox(
        &self,
        cx: &mut JSContext,
        spidermonkey_id: u32,
        coverage: BlackboxCoverage,
    ) {
        let event = DomRoot::upcast::<Event>(DebuggerUnblackboxEvent::new(
            cx,
            self.upcast(),
            spidermonkey_id,
            coverage,
        ));
        assert!(
            event.fire(cx, self.upcast()),
            "Guaranteed by DebuggerUnblackboxEvent::new"
        );
    }

    pub(crate) fn pipeline_id(&self) -> PipelineId {
        self.pipeline_id
    }

    /// Get the parameter names of a debuggee function, using the callback registered by debugger.js.
    /// Returns `None` if no callback has been registered or the callback fails.
    pub(crate) fn function_parameter_names(
        &self,
        cx: &mut JSContext,
        function: HandleValue,
    ) -> Option<Vec<String>> {
        let callback = self
            .get_function_parameter_names
            .borrow()
            .as_ref()
            .map(|callback| callback.root(cx))?;
        let names = callback
            .Call__(cx, function, ExceptionHandling::Report)
            .ok()?;
        Some(names.into_iter().map(String::from).collect())
    }
}

impl DebuggerGlobalScopeMethods<crate::DomTypeHolder> for DebuggerGlobalScope {
    // check-tidy: no specs after this line
    fn NotifyNewSource(&self, args: &NotifyNewSource) {
        let Some(devtools_chan) = self.as_global_scope().devtools_chan() else {
            return;
        };
        let pipeline_id = PipelineId {
            namespace_id: PipelineNamespaceId(args.pipelineId.namespaceId),
            index: Index::new(args.pipelineId.index).expect("`pipelineId.index` must not be zero"),
        };

        if let Some(introduction_type) = args.introductionType.as_ref() {
            // Check the `introductionType` and `url`, decide whether or not to create a source actor, and if so,
            // tell the devtools server to create a source actor. Based on the Firefox impl in:
            // - getDebuggerSourceURL() <https://searchfox.org/mozilla-central/rev/85667ab51e4b2a3352f7077a9ee43513049ed2d6/devtools/server/actors/utils/source-url.js#7-42>
            // - getSourceURL() <https://searchfox.org/mozilla-central/rev/85667ab51e4b2a3352f7077a9ee43513049ed2d6/devtools/server/actors/source.js#67-109>
            // - resolveSourceURL() <https://searchfox.org/mozilla-central/rev/85667ab51e4b2a3352f7077a9ee43513049ed2d6/devtools/server/actors/source.js#48-66>
            // - SourceActor#_isInlineSource <https://searchfox.org/mozilla-central/rev/85667ab51e4b2a3352f7077a9ee43513049ed2d6/devtools/server/actors/source.js#130-143>
            // - SourceActor#url <https://searchfox.org/mozilla-central/rev/85667ab51e4b2a3352f7077a9ee43513049ed2d6/devtools/server/actors/source.js#157-162>

            // Firefox impl: getDebuggerSourceURL(), getSourceURL()
            // TODO: handle `about:srcdoc` case (see Firefox getDebuggerSourceURL())
            // TODO: remove trailing details that may have been appended by SpiderMonkey
            // (currently impossible to do robustly due to <https://bugzilla.mozilla.org/show_bug.cgi?id=1982001>)
            let url_original = args.url.str();
            // FIXME: use page/worker url as base here
            let url_original = ServoUrl::parse(&url_original).ok();

            // If the source has a `urlOverride` (aka `displayURL` aka `//# sourceURL`), it should be a valid url,
            // possibly relative to the page/worker url, and we should treat the source as coming from that url for
            // devtools purposes, including the file tree in the Sources tab.
            // Firefox impl: getSourceURL()
            let url_override = args
                .urlOverride
                .as_ref()
                .map(|url| url.str())
                // FIXME: use page/worker url as base here, not `url_original`
                .and_then(|url| ServoUrl::parse_with_base(url_original.as_ref(), &url).ok());

            // If the `introductionType` is “eval or eval-like”, the `url` won’t be meaningful, so ignore these
            // sources unless we have a `urlOverride` (aka `displayURL` aka `//# sourceURL`).
            // Firefox impl: getDebuggerSourceURL(), getSourceURL()
            if [
                IntroductionType::INJECTED_SCRIPT_STR,
                IntroductionType::EVAL_STR,
                IntroductionType::DEBUGGER_EVAL_STR,
                IntroductionType::FUNCTION_STR,
                IntroductionType::JAVASCRIPT_URL_STR,
                IntroductionType::EVENT_HANDLER_STR,
                IntroductionType::DOM_TIMER_STR,
            ]
            .contains(&&*introduction_type.str()) &&
                url_override.is_none()
            {
                debug!(
                    "Not creating debuggee: `introductionType` is `{introduction_type}` but no valid url"
                );
                return;
            }

            // Sources with an `introductionType` of `inlineScript` are generally inline, meaning their contents
            // are a substring of the page markup (hence not known to SpiderMonkey, requiring plumbing in Servo).
            // But sources with a `urlOverride` are not inline, since they get their own place in the Sources tree.
            // nor are sources created for `<iframe srcdoc>`, since they are not necessarily a substring of the
            // page markup as originally sent by the server.
            // Firefox impl: SourceActor#_isInlineSource
            // TODO: handle `about:srcdoc` case (see Firefox SourceActor#_isInlineSource)
            let inline = introduction_type.str() == "inlineScript" && url_override.is_none();
            let Some(url) = url_override.or(url_original) else {
                debug!("Not creating debuggee: no valid url");
                return;
            };

            let worker_id = args.workerId.as_ref().map(|id| id.parse().unwrap());

            let source_info = SourceInfo {
                url,
                introduction_type: introduction_type.str().to_owned(),
                inline,
                worker_id,
                content: (!inline).then(|| args.text.to_string()),
                content_type: None, // TODO
                spidermonkey_id: args.spidermonkeyId,
            };
            if let Err(error) = devtools_chan.send(ScriptToDevtoolsControlMsg::CreateSourceActor(
                self.devtools_to_script_sender.clone(),
                pipeline_id,
                source_info,
            )) {
                warn!("Failed to send to devtools server: {error:?}");
            }
        } else {
            debug!("Not creating debuggee for script with no `introductionType`");
        }
    }

    fn GetPossibleBreakpointsResult(
        &self,
        event: &DebuggerGetPossibleBreakpointsEvent,
        result: Vec<RecommendedBreakpointLocation>,
    ) {
        info!("GetPossibleBreakpointsResult: {event:?} {result:?}");
        let sender = self
            .get_possible_breakpoints_result_sender
            .take()
            .expect("Guaranteed by Self::fire_get_possible_breakpoints()");
        let _ = sender.send(
            result
                .into_iter()
                .map(|entry| devtools_traits::RecommendedBreakpointLocation {
                    script_id: entry.scriptId,
                    offset: entry.offset,
                    line_number: entry.lineNumber,
                    column_number: entry.columnNumber,
                    is_step_start: entry.isStepStart,
                })
                .collect(),
        );
    }

    /// Handle the result from debugger.js executeInGlobal() call.
    ///
    /// The result contains completion value information from the SpiderMonkey Debugger API:
    /// <https://firefox-source-docs.mozilla.org/js/Debugger/Conventions.html#completion-values>
    fn EvalResult(&self, _event: &DebuggerEvalEvent, result: &EvalResult) {
        let sender = self
            .eval_result_sender
            .take()
            .expect("Guaranteed by Self::fire_eval()");

        let has_exception = result.hasException.unwrap_or(false);
        let value = match serde_json::from_str::<devtools_traits::DebuggerValue>(
            &result.serializedValue.str(),
        ) {
            Ok(value) => value,
            Err(error) => {
                warn!("Failed to parse serialized debugger eval value: {error}");
                devtools_traits::DebuggerValue::StringValue(
                    "failed to parse eval result".to_string(),
                )
            },
        };

        let exception_message = result
            .exceptionMessage
            .as_ref()
            .map(|message| message.str().to_string());

        let reply = EvaluateJSReply {
            value,
            exception_message,
            has_exception,
        };

        let _ = sender.send(reply);
    }

    fn RegisterObjectActor(
        &self,
        pipeline_id: &PipelineIdInit,
        worker_id: Option<DOMString>,
        serialized_value: DOMString,
    ) -> Option<DOMString> {
        let pipeline_id = PipelineId {
            namespace_id: PipelineNamespaceId(pipeline_id.namespaceId),
            index: Index::new(pipeline_id.index).expect("`pipelineId.index` must not be zero"),
        };
        let worker_id = worker_id.and_then(|id| id.str().parse().ok());
        let chan = self.upcast::<GlobalScope>().devtools_chan()?;
        let (tx, rx) = channel::<String>().unwrap();

        let value =
            match serde_json::from_str::<devtools_traits::DebuggerValue>(&serialized_value.str()) {
                Ok(value) => value,
                Err(error) => {
                    warn!("Failed to parse serialized debugger object value: {error}");
                    return None;
                },
            };

        let msg = ScriptToDevtoolsControlMsg::CreateObjectActor(tx, pipeline_id, worker_id, value);
        let _ = chan.send(msg);

        rx.recv().ok().map(DOMString::from)
    }

    fn PauseAndRespond(
        &self,
        pipeline_id: &PipelineIdInit,
        frame_offset: &FrameOffset,
        pause_reason: &PauseReason,
    ) {
        let pipeline_id = PipelineId {
            namespace_id: PipelineNamespaceId(pipeline_id.namespaceId),
            index: Index::new(pipeline_id.index).expect("`pipelineId.index` must not be zero"),
        };

        let frame_offset = devtools_traits::FrameOffset {
            actor: frame_offset.frameActorId.clone().into(),
            column: frame_offset.column,
            line: frame_offset.line,
        };

        let pause_reason = devtools_traits::PauseReason {
            type_: pause_reason.type_.clone().into(),
            on_next: pause_reason.onNext,
        };

        if let Some(chan) = self.upcast::<GlobalScope>().devtools_chan() {
            let msg =
                ScriptToDevtoolsControlMsg::DebuggerPause(pipeline_id, frame_offset, pause_reason);
            let _ = chan.send(msg);
        }

        with_script_thread(|script_thread| {
            script_thread.enter_debugger_pause_loop();
        });
    }

    fn RegisterFrameActor(
        &self,
        pipeline_id: &PipelineIdInit,
        result: &FrameInfo,
    ) -> Option<DOMString> {
        let pipeline_id = PipelineId {
            namespace_id: PipelineNamespaceId(pipeline_id.namespaceId),
            index: Index::new(pipeline_id.index).expect("`pipelineId.index` must not be zero"),
        };

        let chan = self.upcast::<GlobalScope>().devtools_chan()?;
        let (tx, rx) = channel::<String>().unwrap();

        let this_value = match serde_json::from_str::<devtools_traits::DebuggerValue>(
            &result.serializedThis.str(),
        ) {
            Ok(this_value) => this_value,
            Err(error) => {
                warn!("Failed to parse serialized debugger frame this value: {error}");
                return None;
            },
        };

        let frame = devtools_traits::FrameInfo {
            display_name: result.displayName.clone().map(String::from),
            on_stack: result.onStack,
            oldest: result.oldest,
            this_value,
            terminated: result.terminated,
            type_: result.type_.clone().into(),
            url: result.url.clone().into(),
        };
        let msg = ScriptToDevtoolsControlMsg::CreateFrameActor(tx, pipeline_id, frame);
        let _ = chan.send(msg);

        rx.recv().ok().map(DOMString::from)
    }

    fn ListFramesResult(&self, frame_actor_ids: Vec<DOMString>) {
        info!("ListFramesResult: {frame_actor_ids:?}");
        let sender = self
            .get_list_frame_result_sender
            .take()
            .expect("Guaranteed by Self::fire_list_frames()");

        let _ = sender.send(frame_actor_ids.into_iter().map(|i| i.into()).collect());
    }

    fn RegisterEnvironmentActor(
        &self,
        pipeline_id: &PipelineIdInit,
        worker_id: Option<DOMString>,
        environment: &EnvironmentInfo,
        parent: Option<DOMString>,
        actor: Option<DOMString>,
    ) -> Option<DOMString> {
        let pipeline_id = PipelineId {
            namespace_id: PipelineNamespaceId(pipeline_id.namespaceId),
            index: Index::new(pipeline_id.index).expect("`pipelineId.index` must not be zero"),
        };
        let worker_id = worker_id.and_then(|id| id.str().parse().ok());
        let chan = self.upcast::<GlobalScope>().devtools_chan()?;
        let (tx, rx) = channel::<String>().unwrap();

        let binding_variables = match serde_json::from_str::<Vec<devtools_traits::PropertyDescriptor>>(
            &environment.serializedBindings.str(),
        ) {
            Ok(binding_variables) => binding_variables,
            Err(error) => {
                warn!("Failed to parse serialized debugger environment bindings: {error}");
                return None;
            },
        };
        let object = match environment.serializedObject.as_ref() {
            Some(serialized_object) => {
                match serde_json::from_str::<DebuggerValue>(&serialized_object.str()) {
                    Ok(object) => Some(object),
                    Err(error) => {
                        warn!("Failed to parse serialized debugger environment object: {error}");
                        return None;
                    },
                }
            },
            None => None,
        };
        let environment = devtools_traits::EnvironmentInfo {
            type_: environment.type_.clone().map(String::from),
            scope_kind: environment.scopeKind.clone().map(String::from),
            function_display_name: environment.functionDisplayName.clone().map(String::from),
            object,
            binding_variables,
        };

        let msg = ScriptToDevtoolsControlMsg::CreateEnvironmentActor(
            tx,
            pipeline_id,
            worker_id,
            environment,
            parent.map(String::from),
            actor.map(String::from),
        );
        let _ = chan.send(msg);

        rx.recv().ok().map(DOMString::from)
    }

    fn SetGetFunctionParameterNamesCallback(
        &self,
        callback: RootedCallback<GetFunctionParameterNames>,
    ) {
        *self.get_function_parameter_names.borrow_mut() = Some(callback.to_traced());
    }

    fn GetEnvironmentResult(&self, environment_actor_id: DOMString) {
        let sender = self
            .get_environment_result_sender
            .take()
            .expect("Guaranteed by Self::fire_get_environment()");

        let _ = sender.send(environment_actor_id.into());
    }
}

impl HasOrigin for DebuggerGlobalScope {
    fn origin(&self) -> MutableOrigin {
        DebuggerGlobalScope::origin(self)
    }
}
