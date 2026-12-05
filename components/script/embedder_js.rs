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
        JSValue::Boolean(b) => b.to_jsval(cx, out),
        JSValue::Number(n) => n.to_jsval(cx, out),
        JSValue::String(s) => s.to_jsval(cx, out),
        JSValue::Element(..) |
        JSValue::ShadowRoot(..) |
        JSValue::Frame(..) |
        JSValue::Window(..) => todo!(),
        JSValue::Array(a) => {
            rooted_vec!(let mut values);
            for v in a {
                rooted!(&in(cx) let mut value: JSVal);
                let inner_ports = jsvalue_to_jsval(cx, global, v, value.handle_mut());
                values.push(Heap::boxed(value.get()));
                ports.extend(inner_ports);
            }
            values.to_jsval(cx, out);
        },
        JSValue::Object(o) => {
            rooted!(&in(cx) let mut obj = JS_NewObject(cx, None));
            assert!(!obj.handle().is_null());
            for (key, value) in o {
                let Ok(key) = CString::new(key.as_bytes()) else {
                    continue;
                };
                rooted!(&in(cx) let mut js_value: JSVal);
                let inner_ports = jsvalue_to_jsval(cx, global, value, js_value.handle_mut());
                assert!(JS_DefineProperty(
                    cx,
                    obj.handle(),
                    &key,
                    js_value.handle(),
                    PropertyFlags::ENUMERABLE,
                ));
                ports.extend(inner_ports);
            }
        },
        JSValue::MessagePort { id, entangled, .. } => {
            let mut port_impl = MessagePortImpl::new(*id);
            port_impl.entangle(*entangled);
            port_impl.start();
            port_impl.set_has_been_shipped();
            let port = MessagePort::transfer_receive(cx, global, *id, port_impl).unwrap();
            port.to_jsval(cx, out);
            ports.push(port);
        },
    }
    ports
}
