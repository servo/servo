/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::HandleObject;
use script_bindings::reflector::{Reflector, reflect_dom_object_with_proto};
use servo_url::ImmutableOrigin;

use crate::dom::bindings::codegen::Bindings::RTCCertificateBinding::RTCCertificateMethods;
use crate::dom::bindings::root::DomRoot;
use crate::dom::window::Window;

#[dom_struct]
pub(crate) struct RTCCertificate {
    reflector: Reflector,
    /// <https://w3c.github.io/webrtc-pc/#dom-rtccertificate-expires>
    expires: u64,
    /// <https://w3c.github.io/webrtc-pc/#dfn-origin>
    #[no_trace]
    origin: ImmutableOrigin,
    // TODO: [[KeyingMaterialHandle]], [[Certificate]] internal slots
}

impl RTCCertificate {
    pub(crate) fn new_inherited(expires: u64, origin: ImmutableOrigin) -> RTCCertificate {
        RTCCertificate {
            reflector: Reflector::new(),
            expires,
            origin,
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        expires: u64,
        origin: ImmutableOrigin,
    ) -> DomRoot<RTCCertificate> {
        RTCCertificate::new_with_proto(cx, window, None, expires, origin)
    }

    fn new_with_proto(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        expires: u64,
        origin: ImmutableOrigin,
    ) -> DomRoot<RTCCertificate> {
        reflect_dom_object_with_proto(
            cx,
            Box::new(RTCCertificate::new_inherited(expires, origin)),
            window,
            proto,
        )
    }
}

impl RTCCertificateMethods<crate::DomTypeHolder> for RTCCertificate {
    /// <https://w3c.github.io/webrtc-pc/#dom-rtccertificate-expires>
    fn Expires(&self) -> u64 {
        self.expires
    }
}
