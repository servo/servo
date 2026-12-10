/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::HandleObject;
use script_bindings::reflector::reflect_dom_object_with_proto;

use crate::dom::bindings::codegen::Bindings::RTCErrorBinding::{
    RTCErrorDetailType, RTCErrorInit, RTCErrorMethods,
};
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::domexception::DOMException;
use crate::dom::window::Window;

#[dom_struct]
pub(crate) struct RTCError {
    exception: DOMException,
    error_detail: RTCErrorDetailType,
    sdp_line_number: Option<i32>,
    sctp_cause_code: Option<i32>,
    received_alert: Option<u32>,
    sent_alert: Option<u32>,
}

impl RTCError {
    fn new_inherited(init: &RTCErrorInit, message: DOMString) -> RTCError {
        RTCError {
            exception: DOMException::new_inherited(
                message,
                DOMString::from_static("OperationError"),
            ),
            error_detail: init.errorDetail,
            sdp_line_number: init.sdpLineNumber,
            sctp_cause_code: init.sctpCauseCode,
            received_alert: init.receivedAlert,
            sent_alert: init.sentAlert,
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        init: &RTCErrorInit,
        message: DOMString,
    ) -> DomRoot<RTCError> {
        Self::new_with_proto(cx, window, None, init, message)
    }

    fn new_with_proto(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        init: &RTCErrorInit,
        message: DOMString,
    ) -> DomRoot<RTCError> {
        reflect_dom_object_with_proto(
            cx,
            Box::new(RTCError::new_inherited(init, message)),
            window,
            proto,
        )
    }
}

impl RTCErrorMethods<crate::DomTypeHolder> for RTCError {
    /// <https://www.w3.org/TR/webrtc/#dom-rtcerror-constructor>
    fn Constructor(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        init: &RTCErrorInit,
        message: DOMString,
    ) -> DomRoot<RTCError> {
        // Step 1. Let init be the constructor's first argument.
        // Step 2. Let message be the constructor's second argument.
        // Step 3. Let e be a new RTCError object.
        // Step 4. Invoke the DOMException constructor of e with the message argument set to message
        // and the name argument set to "OperationError".
        //
        // NOTE: Step 4 is done in `RTCError::new_inherited`.
        //
        // Step 5. Set all RTCError attributes of e to the value of the corresponding attribute in
        // init if it is present, otherwise set it to null.
        // Step 6. Return e.
        RTCError::new_with_proto(cx, window, proto, init, message)
    }

    /// <https://www.w3.org/TR/webrtc/#dom-rtcerror-errordetail>
    fn ErrorDetail(&self) -> RTCErrorDetailType {
        self.error_detail
    }

    /// <https://www.w3.org/TR/webrtc/#dom-rtcerror-sdplinenumber>
    fn GetSdpLineNumber(&self) -> Option<i32> {
        self.sdp_line_number
    }

    /// <https://www.w3.org/TR/webrtc/#dom-rtcerror-sctpcausecode>
    fn GetSctpCauseCode(&self) -> Option<i32> {
        self.sctp_cause_code
    }

    /// <https://www.w3.org/TR/webrtc/#dom-rtcerror-receivedalert>
    fn GetReceivedAlert(&self) -> Option<u32> {
        self.received_alert
    }

    /// <https://www.w3.org/TR/webrtc/#dom-rtcerror-sentalert>
    fn GetSentAlert(&self) -> Option<u32> {
        self.sent_alert
    }
}
