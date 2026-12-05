/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

use std::ffi::CString;

use embedder_traits::JSValue;
use js::context::JSContext;
use js::conversions::ToJSValConvertible;
use js::jsapi::Heap;
use js::jsval::{JSVal, NullValue};
use js::rust::MutableHandleValue;
use script_bindings::js::{JS_DefineProperty, JS_NewObject, PropertyFlags};
use script_bindings::root::DomRoot;
use servo_constellation_traits::MessagePortImpl;

use crate::dom::bindings::transferable::Transferable;
use crate::dom::globalscope::GlobalScope;
use crate::dom::messageport::MessagePort;

pub(crate) fn jsvalue_to_jsval(
    cx: &mut JSContext,
    global: &GlobalScope,
    data: &JSValue,
    mut out: MutableHandleValue,
) -> Vec<DomRoot<MessagePort>> {
    let mut ports = vec![];
    match data {
        JSValue::Undefined => ().to_jsval(cx, out),
        JSValue::Null => out.set(NullValue()),
        JSValue::Boolean(value) => value.to_jsval(cx, out),
        JSValue::Number(value) => value.to_jsval(cx, out),
        JSValue::String(value) => value.to_jsval(cx, out),
        JSValue::Element(..) |
        JSValue::ShadowRoot(..) |
        JSValue::Frame(..) |
        JSValue::Window(..) => todo!(),
        JSValue::Array(array) => {
            rooted_vec!(let mut values);
            for value in array {
                rooted!(&in(cx) let mut js_value: JSVal);
                let inner_ports = jsvalue_to_jsval(cx, global, value, js_value.handle_mut());
                values.push(Heap::boxed(js_value.get()));
                ports.extend(inner_ports);
            }
            values.to_jsval(cx, out);
        },
        JSValue::Object(object) => {
            rooted!(&in(cx) let mut js_object = JS_NewObject(cx, None));
            assert!(!js_object.handle().is_null());
            for (key, value) in object {
                let Ok(key) = CString::new(key.as_bytes()) else {
                    continue;
                };
                rooted!(&in(cx) let mut js_value: JSVal);
                let inner_ports = jsvalue_to_jsval(cx, global, value, js_value.handle_mut());
                assert!(JS_DefineProperty(
                    cx,
                    js_object.handle(),
                    &key,
                    js_value.handle(),
                    PropertyFlags::ENUMERABLE,
                ));
                ports.extend(inner_ports);
            }
        },
        JSValue::MessagePort(serialized_message_port) => {
            let message_port_id = serialized_message_port.id;
            let mut port_impl = MessagePortImpl::new(serialized_message_port.id);
            port_impl.entangle(serialized_message_port.entangled_id);
            port_impl.set_has_been_shipped();
            let port =
                MessagePort::transfer_receive(cx, global, message_port_id, port_impl).unwrap();
            port.to_jsval(cx, out);
            ports.push(port);
        },
    }
    ports
}
