/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use embedder_traits::{
    GenericJavaScriptValue, JSValue, JavaScriptEvaluationError, JavaScriptEvaluationId,
};
use rustc_hash::FxHashMap;
use servo_base::id::{MessagePortId, WebViewId};
use servo_constellation_traits::EmbedderToConstellationMessage;

use crate::MessagePort;
use crate::message_port::MessagePortInner;
use crate::proxies::ConstellationProxy;

/// The JavaScript value produced by evaluation of a script.
pub type JavaScriptValue = GenericJavaScriptValue<MessagePort>;

struct PendingEvaluation {
    callback: Box<dyn FnOnce(Result<JavaScriptValue, JavaScriptEvaluationError>)>,
}

pub(crate) struct JavaScriptEvaluator {
    current_id: Cell<JavaScriptEvaluationId>,
    constellation_proxy: ConstellationProxy,
    pending_evaluations: RefCell<FxHashMap<JavaScriptEvaluationId, PendingEvaluation>>,
    message_ports: RefCell<FxHashMap<MessagePortId, Weak<MessagePortInner>>>,
}

impl JavaScriptEvaluator {
    pub(crate) fn new(constellation_proxy: ConstellationProxy) -> Self {
        Self {
            current_id: JavaScriptEvaluationId(0).into(),
            constellation_proxy,
            pending_evaluations: Default::default(),
            message_ports: Default::default(),
        }
    }

    pub(crate) fn constellation_proxy(&self) -> &ConstellationProxy {
        &self.constellation_proxy
    }

    fn generate_id(&self) -> JavaScriptEvaluationId {
        let next_id = JavaScriptEvaluationId(self.current_id.get().0 + 1);
        self.current_id.replace(next_id)
    }

    pub(crate) fn evaluate(
        &self,
        webview_id: WebViewId,
        script: String,
        callback: Box<dyn FnOnce(Result<JavaScriptValue, JavaScriptEvaluationError>)>,
    ) {
        let evaluation_id = self.generate_id();
        self.constellation_proxy
            .send(EmbedderToConstellationMessage::EvaluateJavaScript(
                webview_id,
                evaluation_id,
                script,
            ));
        self.pending_evaluations
            .borrow_mut()
            .insert(evaluation_id, PendingEvaluation { callback });
    }

    pub(crate) fn finish_evaluation(
        self: &Rc<Self>,
        evaluation_id: JavaScriptEvaluationId,
        result: Result<JSValue, JavaScriptEvaluationError>,
    ) {
        let pending_evaluation = self
            .pending_evaluations
            .borrow_mut()
            .remove(&evaluation_id)
            .expect("Received request to finish unknown JavaScript evaluation.");
        (pending_evaluation.callback)(
            result.map(|value| self.convert_private_script_result_to_public(value)),
        );
    }

    pub(crate) fn handle_post_message(
        self: &Rc<Self>,
        message_port_id: MessagePortId,
        data: JSValue,
    ) {
        let value = self.convert_private_script_result_to_public(data);
        let Some(message_port) = self
            .message_ports
            .borrow()
            .get(&message_port_id)
            .and_then(Weak::upgrade)
        else {
            return;
        };
        message_port.handle_message(value);
    }

    fn convert_private_script_result_to_public(self: &Rc<Self>, value: JSValue) -> JavaScriptValue {
        value.convert(&|serialized_message_port| {
            let message_port = MessagePort::new(
                self.clone(),
                serialized_message_port.id,
                serialized_message_port.entangled_id,
            );
            let existing = self
                .message_ports
                .borrow_mut()
                .insert(serialized_message_port.id, message_port.downgrade());
            debug_assert!(existing.is_none());
            message_port
        })
    }

    pub(crate) fn remove_message_port(&self, id: MessagePortId) {
        self.message_ports.borrow_mut().remove(&id);
    }
}
