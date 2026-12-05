/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use embedder_traits::SerializedMessagePort;
use servo_base::id::MessagePortId;
use servo_constellation_traits::EmbedderToConstellationMessage;

use crate::javascript_evaluator::{JavaScriptEvaluator, JavaScriptValue};

type MessagePortCallback = Box<dyn FnMut(JavaScriptValue)>;

pub(crate) struct MessagePortInner {
    javascript_evaluator: Rc<JavaScriptEvaluator>,
    port_id: MessagePortId,
    entangled_port_id: MessagePortId,
    pending_messages: RefCell<Vec<JavaScriptValue>>,
    callback: RefCell<Option<MessagePortCallback>>,
    shipped: Cell<bool>,
}

impl Drop for MessagePortInner {
    fn drop(&mut self) {
        if !self.shipped.get() {
            self.javascript_evaluator.constellation_proxy().send(
                EmbedderToConstellationMessage::MessagePortDropped(self.port_id),
            );
        }
        self.javascript_evaluator.remove_message_port(self.port_id);
    }
}

impl MessagePortInner {
    pub(crate) fn handle_message(&self, message: JavaScriptValue) {
        // Taking the callback prevents a double borrow issue if the callback tries to replace the
        // callback in this MessagePort.
        let Some(mut callback) = self.callback.borrow_mut().take() else {
            self.pending_messages.borrow_mut().push(message);
            return;
        };
        (callback)(message);
        self.callback.borrow_mut().get_or_insert(callback);
    }
}

#[derive(Clone)]
pub struct MessagePort(Rc<MessagePortInner>);

impl PartialEq for MessagePort {
    fn eq(&self, other: &Self) -> bool {
        self.0.port_id == other.0.port_id
    }
}

impl std::fmt::Debug for MessagePort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MessagePort")
            .field("port_id", &self.0.port_id)
            .finish()
    }
}

impl From<MessagePort> for SerializedMessagePort {
    fn from(port: MessagePort) -> Self {
        port.0.shipped.set(true);
        Self {
            id: port.0.port_id,
            entangled_id: port.0.entangled_port_id,
        }
    }
}

impl MessagePort {
    pub(crate) fn new(
        javascript_evaluator: Rc<JavaScriptEvaluator>,
        port_id: MessagePortId,
        entangled_port_id: MessagePortId,
    ) -> MessagePort {
        Self(Rc::new(MessagePortInner {
            javascript_evaluator,
            port_id,
            entangled_port_id,
            pending_messages: Default::default(),
            callback: Default::default(),
            shipped: Default::default(),
        }))
    }

    pub(crate) fn downgrade(&self) -> Weak<MessagePortInner> {
        Rc::downgrade(&self.0)
    }

    pub fn post_message(&self, value: JavaScriptValue) {
        if self.0.shipped.get() {
            return;
        }

        self.0.javascript_evaluator.constellation_proxy().send(
            EmbedderToConstellationMessage::PostMessageFromMessagePort(
                self.0.port_id,
                value.convert(&SerializedMessagePort::from),
            ),
        );
    }

    pub fn attach_callback(&self, mut callback: impl FnMut(JavaScriptValue) + 'static) {
        let pending_messages = std::mem::take(&mut *self.0.pending_messages.borrow_mut());
        for pending_message in pending_messages {
            (callback)(pending_message);
        }
        *self.0.callback.borrow_mut() = Some(Box::new(callback));
    }
}
