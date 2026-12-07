/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![cfg_attr(crown, allow(crown::jscontext_first_arg))]

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crossbeam_channel::{Sender, unbounded};
#[cfg(feature = "devtools")]
use devtools_traits::{DevtoolsPageInfo, ScriptToDevtoolsControlMsg};
use dom_struct::dom_struct;
use js::context::JSContext;
use js::jsapi::JSObject;
use js::jsval::UndefinedValue;
use js::rust::{CustomAutoRooterGuard, HandleObject, HandleValue};
use net_traits::request::Referrer;
use script_bindings::cell::DomRefCell;
use script_bindings::reflector::reflect_dom_object_with_proto;
#[cfg(feature = "devtools")]
use servo_base::generic_channel;
use servo_base::id::WorkerId;
use servo_constellation_traits::{StructuredSerializedData, WorkerScriptLoadOrigin};
use uuid::Uuid;

use crate::dom::abstractworker::{MessageData, SimpleWorkerErrorHandler, WorkerScriptMsg};
use crate::dom::bindings::codegen::Bindings::MessagePortBinding::StructuredSerializeOptions;
use crate::dom::bindings::codegen::Bindings::WorkerBinding::{WorkerMethods, WorkerOptions};
use crate::dom::bindings::codegen::UnionTypes::TrustedScriptURLOrUSVString;
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::structuredclone;
use crate::dom::bindings::trace::CustomTraceable;
use crate::dom::dedicatedworkerglobalscope::{
    DedicatedWorkerGlobalScope, DedicatedWorkerScriptMsg,
};
use crate::dom::eventtarget::EventTarget;
use crate::dom::globalscope::GlobalScope;
use crate::dom::messageevent::MessageEvent;
use crate::dom::sharedworkerglobalscope::SharedWorkerGlobalScope;
use crate::dom::trustedtypes::trustedscripturl::TrustedScriptURL;
use crate::dom::window::Window;
use crate::dom::workerglobalscope::{WorkerGlobalScope, prepare_workerscope_init};
use crate::realms::enter_auto_realm;
use crate::runtime::script_runtime::ThreadSafeJSContext;
use crate::tasks::task::TaskOnce;
use crate::url::ensure_blob_referenced_by_url_is_kept_alive;

pub(crate) type TrustedWorkerAddress = Trusted<Worker>;

/// <https://html.spec.whatwg.org/multipage/#worker>
#[dom_struct]
pub(crate) struct Worker {
    eventtarget: EventTarget,
    /// Sender to the Receiver associated with the DedicatedWorkerGlobalScope
    /// this Worker created.
    sender: Sender<DedicatedWorkerScriptMsg>,
    #[conditional_malloc_size_of]
    closing: Arc<AtomicBool>,
    terminated: Cell<bool>,
    #[ignore_malloc_size_of = "mozjs"]
    #[no_trace]
    context_for_interrupt: DomRefCell<Option<ThreadSafeJSContext>>,
}

impl Worker {
    fn new_inherited(sender: Sender<DedicatedWorkerScriptMsg>, closing: Arc<AtomicBool>) -> Worker {
        Worker {
            eventtarget: EventTarget::new_inherited(),
            sender,
            closing,
            terminated: Cell::new(false),
            context_for_interrupt: Default::default(),
        }
    }

    fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        proto: Option<HandleObject>,
        sender: Sender<DedicatedWorkerScriptMsg>,
        closing: Arc<AtomicBool>,
    ) -> DomRoot<Worker> {
        reflect_dom_object_with_proto(
            cx,
            Box::new(Worker::new_inherited(sender, closing)),
            global,
            proto,
        )
    }

    pub(crate) fn is_terminated(&self) -> bool {
        self.terminated.get()
    }

    pub(crate) fn set_context_for_interrupt(&self, cx: ThreadSafeJSContext) {
        assert!(
            self.context_for_interrupt.borrow().is_none(),
            "Context for interrupt must be set only once"
        );
        *self.context_for_interrupt.borrow_mut() = Some(cx);
    }

    pub(crate) fn handle_message(
        address: TrustedWorkerAddress,
        data: StructuredSerializedData,
        cx: &mut JSContext,
    ) {
        let worker = address.root();

        if worker.is_terminated() {
            return;
        }

        let global = worker.global();
        let target = worker.upcast();
        let mut realm = enter_auto_realm(cx, target);
        let cx = &mut realm.current_realm();
        rooted!(&in(cx) let mut message = UndefinedValue());
        if let Ok(ports) = structuredclone::read(cx, &global, data, message.handle_mut()) {
            MessageEvent::dispatch_jsval(cx, target, &global, message.handle(), None, None, ports);
        } else {
            // Step 4 of the "port post message steps" of the implicit messageport, fire messageerror.
            MessageEvent::dispatch_error(cx, target, &global);
        }
    }

    pub(crate) fn dispatch_simple_error(
        cx: &mut js::context::JSContext,
        address: TrustedWorkerAddress,
    ) {
        let worker = address.root();
        worker.upcast().fire_event(cx, atom!("error"));
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-dedicatedworkerglobalscope-postmessage>
    fn post_message_impl(
        &self,
        cx: &mut JSContext,
        message: HandleValue,
        transfer: CustomAutoRooterGuard<Vec<*mut JSObject>>,
    ) -> ErrorResult {
        let data = structuredclone::write(cx, message, Some(transfer))?;
        let address = Trusted::new(self);

        // NOTE: step 9 of https://html.spec.whatwg.org/multipage/#dom-messageport-postmessage
        // indicates that a nonexistent communication channel should result in a silent error.
        let _ = self.sender.send(DedicatedWorkerScriptMsg::CommonWorker(
            address,
            WorkerScriptMsg::DOMMessage(MessageData {
                origin: self.global().origin().immutable().clone(),
                pipeline_id: self.global().pipeline_id(),
                data: Box::new(data),
            }),
        ));
        Ok(())
    }
}

impl WorkerMethods<crate::DomTypeHolder> for Worker {
    /// <https://html.spec.whatwg.org/multipage/#dom-worker>
    fn Constructor(
        cx: &mut JSContext,
        global: &GlobalScope,
        proto: Option<HandleObject>,
        script_url: TrustedScriptURLOrUSVString,
        worker_options: &WorkerOptions,
    ) -> Fallible<DomRoot<Worker>> {
        // Step 1: Let compliantScriptURL be the result of invoking the
        // Get Trusted Type compliant string algorithm with TrustedScriptURL,
        // this's relevant global object, scriptURL, "Worker constructor", and "script".
        let compliant_script_url = TrustedScriptURL::get_trusted_type_compliant_string(
            cx,
            global,
            script_url,
            "Worker constructor",
        )?;
        // Step 2. Let outsideSettings be this's relevant settings object.
        // Step 3. Let workerURL be the result of encoding-parsing a URL given compliantScriptURL,
        // relative to outsideSettings.
        // TODO: Locking the URL should eventually happen inside encoding_parse_a_url, since most callers
        // will expect their blobs to be kept alive...
        let Ok(worker_url) = global
            .encoding_parse_a_url(&compliant_script_url.str())
            .map(|url| ensure_blob_referenced_by_url_is_kept_alive(global, url))
        else {
            // Step 4. If workerURL is failure, then throw a "SyntaxError" DOMException.
            return Err(Error::Syntax(None));
        };

        let (sender, receiver) = unbounded();
        let closing = Arc::new(AtomicBool::new(false));
        let worker = Worker::new(cx, global, proto, sender.clone(), closing.clone());
        let worker_ref = Trusted::new(&*worker);

        let worker_load_origin = WorkerScriptLoadOrigin {
            referrer_url: match global.get_referrer() {
                Referrer::Client(url) => Some(url),
                Referrer::ReferrerUrl(url) => Some(url),
                _ => None,
            },
            referrer_policy: global.get_referrer_policy(),
            pipeline_id: global.pipeline_id(),
        };

        let webview_id = global
            .webview_id()
            .expect("Global object must have a WebViewId");
        let browsing_context = global
            .downcast::<Window>()
            .map(|w| w.window_proxy().browsing_context_id())
            .or_else(|| {
                global
                    .downcast::<DedicatedWorkerGlobalScope>()
                    .and_then(|w| w.browsing_context())
                    .or_else(|| {
                        global
                            .downcast::<SharedWorkerGlobalScope>()
                            .and_then(|w| w.browsing_context())
                    })
            });

        #[cfg(feature = "devtools")]
        let (devtools_sender, devtools_receiver) = generic_channel::channel().unwrap();

        // Set the devtools sender to None to disable DebuggerGlobal if not needed.
        // This allows us to not change the type of devtools_receiver.
        let devtools_sender = if global.devtools_chan().is_some() {
            Some(devtools_sender)
        } else {
            None
        };

        let worker_id = WorkerId(Uuid::new_v4());
        #[cfg(feature = "devtools")]
        if let Some(chan) = global.devtools_chan() {
            let pipeline_id = global.pipeline_id();
            let title = format!("Worker for {}", worker_url.url());
            if let Some(browsing_context) = browsing_context {
                let page_info = DevtoolsPageInfo {
                    title,
                    url: worker_url.url(),
                    is_top_level_global: false,
                    is_service_worker: false,
                };
                let _ = chan.send(ScriptToDevtoolsControlMsg::NewGlobal(
                    (browsing_context, pipeline_id, Some(worker_id), webview_id),
                    devtools_sender.as_ref().unwrap().clone(),
                    page_info,
                ));
            }
        }

        #[cfg(feature = "webgl")]
        let webgl_chan = global
            .downcast::<Window>()
            .and_then(|window| window.webgl_chan());
        let init = prepare_workerscope_init(
            global,
            global.is_secure_context(),
            global.origin().immutable().clone(),
            #[cfg(feature = "devtools")]
            devtools_sender,
            Some(worker_id),
            #[cfg(feature = "webgl")]
            webgl_chan,
        );
        let animation_frame_provider_supported = global
            .downcast::<DedicatedWorkerGlobalScope>()
            .map(|worker| worker.animation_frame_provider_supported_flag())
            .unwrap_or_else(|| Arc::new(AtomicBool::new(init.animation_frame_provider_supported)));

        let (control_sender, control_receiver) = unbounded();
        let (context_sender, context_receiver) = unbounded();

        let event_loop_sender = global
            .event_loop_sender()
            .expect("Tried to create a worker in a worker while not handling a message?");
        let join_handle = DedicatedWorkerGlobalScope::run_worker_scope(
            init,
            webview_id,
            worker_url,
            #[cfg(feature = "devtools")]
            devtools_receiver,
            worker_ref,
            event_loop_sender,
            sender,
            receiver,
            worker_load_origin,
            worker_options,
            closing.clone(),
            animation_frame_provider_supported.clone(),
            global.image_cache(),
            browsing_context,
            #[cfg(feature = "webgpu")]
            global.wgpu_id_hub(),
            control_receiver,
            context_sender,
            global.insecure_requests_policy(),
            global.policy_container(),
            Arc::new(global.font_context().new_for_worker()),
        );

        let context = context_receiver
            .recv()
            .expect("Couldn't receive a context for worker.");

        worker.set_context_for_interrupt(context.clone());
        global.track_worker(
            closing,
            animation_frame_provider_supported,
            join_handle,
            control_sender,
            context,
        );

        Ok(worker)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-worker-postmessage>
    fn PostMessage(
        &self,
        cx: &mut JSContext,
        message: HandleValue,
        transfer: CustomAutoRooterGuard<Vec<*mut JSObject>>,
    ) -> ErrorResult {
        self.post_message_impl(cx, message, transfer)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-worker-postmessage>
    fn PostMessage_(
        &self,
        cx: &mut JSContext,
        message: HandleValue,
        options: &StructuredSerializeOptions,
    ) -> ErrorResult {
        auto_root!(&in(cx) let guard =
            options
                .transfer
                .iter()
                .map(|js| js.get())
                .collect::<Vec<_>>());
        self.post_message_impl(cx, message, guard)
    }

    /// <https://html.spec.whatwg.org/multipage/#terminate-a-worker>
    fn Terminate(&self) {
        // Step 1
        if self.closing.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(control) = self
            .global()
            .downcast::<WorkerGlobalScope>()
            .and_then(WorkerGlobalScope::shared_worker_control)
        {
            control.wake_waiters();
        }

        // Step 2
        self.terminated.set(true);

        // Step 3
        if let Some(cx) = self.context_for_interrupt.borrow().as_ref() {
            cx.request_interrupt_callback()
        }
    }

    // https://html.spec.whatwg.org/multipage/#handler-worker-onmessage
    event_handler!(message, GetOnmessage, SetOnmessage);

    // https://html.spec.whatwg.org/multipage/#handler-worker-onmessageerror
    event_handler!(messageerror, GetOnmessageerror, SetOnmessageerror);

    // https://html.spec.whatwg.org/multipage/#handler-workerglobalscope-onerror
    event_handler!(error, GetOnerror, SetOnerror);
}

impl TaskOnce for SimpleWorkerErrorHandler<Worker> {
    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    fn run_once(self, cx: &mut JSContext) {
        Worker::dispatch_simple_error(cx, self.addr);
    }
}
