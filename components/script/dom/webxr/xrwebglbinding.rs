/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::rust::HandleObject;
use js::context::JSContext;
use script_bindings::num::Finite;
use script_bindings::reflector::{Reflector, reflect_dom_object_with_proto};

use crate::dom::bindings::codegen::Bindings::XRViewBinding::XREye;
use crate::dom::bindings::codegen::Bindings::XRWebGLBindingBinding::XRWebGLBinding_Binding::XRWebGLBindingMethods;
use crate::dom::bindings::codegen::Bindings::WebGLRenderingContextBinding::WebGLRenderingContext_Binding::WebGLRenderingContextMethods;
use crate::dom::bindings::codegen::Bindings::XRWebGLBindingBinding::{
    XRCubeLayerInit, XRCylinderLayerInit, XREquirectLayerInit, XRProjectionLayerInit,
    XRQuadLayerInit,
};
use crate::dom::bindings::codegen::UnionTypes::WebGLRenderingContextOrWebGL2RenderingContext;
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::webgl::webglrenderingcontext::WebGLRenderingContext;
use crate::dom::window::Window;
use crate::dom::xrcompositionlayer::XRCompositionLayer;
use crate::dom::xrcubelayer::XRCubeLayer;
use crate::dom::xrcylinderlayer::XRCylinderLayer;
use crate::dom::xrequirectlayer::XREquirectLayer;
use crate::dom::xrframe::XRFrame;
use crate::dom::xrprojectionlayer::XRProjectionLayer;
use crate::dom::xrquadlayer::XRQuadLayer;
use crate::dom::xrsession::XRSession;
use crate::dom::xrview::XRView;
use crate::dom::xrwebglsubimage::XRWebGLSubImage;

#[dom_struct]
pub(crate) struct XRWebGLBinding {
    reflector: Reflector,
    session: Dom<XRSession>,
    context: Dom<WebGLRenderingContext>,
}

impl XRWebGLBinding {
    pub(crate) fn new_inherited(
        session: &XRSession,
        context: &WebGLRenderingContext,
    ) -> XRWebGLBinding {
        XRWebGLBinding {
            reflector: Reflector::new(),
            session: Dom::from_ref(session),
            context: Dom::from_ref(context),
        }
    }

    fn new(
        cx: &mut JSContext,
        global: &Window,
        proto: Option<HandleObject>,
        session: &XRSession,
        context: &WebGLRenderingContext,
    ) -> DomRoot<XRWebGLBinding> {
        reflect_dom_object_with_proto(
            cx,
            Box::new(XRWebGLBinding::new_inherited(session, context)),
            global,
            proto,
        )
    }
}

impl XRWebGLBindingMethods<crate::DomTypeHolder> for XRWebGLBinding {
    /// <https://immersive-web.github.io/layers/#dom-xrwebglbinding-xrwebglbinding>
    fn Constructor(
        cx: &mut JSContext,
        global: &Window,
        proto: Option<HandleObject>,
        session: &XRSession,
        context: WebGLRenderingContextOrWebGL2RenderingContext,
    ) -> Fallible<DomRoot<XRWebGLBinding>> {
        let context = match context {
            WebGLRenderingContextOrWebGL2RenderingContext::WebGLRenderingContext(ctx) => ctx,
            WebGLRenderingContextOrWebGL2RenderingContext::WebGL2RenderingContext(ctx) => {
                ctx.base_context()
            },
        };
        // Step 2. If session’s ended value is true, throw an InvalidStateError and abort these steps.
        if session.is_ended() {
            return Err(Error::InvalidState(Some("XRSession has ended".to_string())));
        }

        // Step 3. If context is lost, throw an InvalidStateError and abort these steps.
        if context.IsContextLost() {
            return Err(Error::InvalidState(Some(
                "WebGL context has been lost".to_string(),
            )));
        }

        // Step 4. If session is not an immersive session, throw an InvalidStateError and abort these steps.
        if !session.is_immersive() {
            return Err(Error::InvalidState(Some(
                "Cannot create XRWebGLBinding for non-immersive session".to_string(),
            )));
        };

        // Step 5. If context’s XR compatible boolean is false, throw an InvalidStateError and abort these steps.
        // TODO: Implement once makeXRCompatible has been implemented

        // Step 6. Initialize binding’s context to context.
        // Step 7. Initialize binding’s session to session.
        // Step 8. Add binding to session’s bindings.
        // Step 9. Return binding.
        Ok(XRWebGLBinding::new(cx, global, proto, session, &context))
    }

    /// <https://immersive-web.github.io/layers/#dom-xrwebglbinding-nativeprojectionscalefactor>
    fn NativeProjectionScaleFactor(&self) -> Finite<f64> {
        Finite::wrap(1.0)
    }

    /// <https://immersive-web.github.io/layers/#dom-xrwebglbinding-usesdepthvalues>
    fn UsesDepthValues(&self) -> bool {
        false
    }

    /// <https://immersive-web.github.io/layers/#dom-xrwebglbinding-createprojectionlayer>
    fn CreateProjectionLayer(
        &self,
        _: &XRProjectionLayerInit,
    ) -> Fallible<DomRoot<XRProjectionLayer>> {
        // https://github.com/servo/servo/issues/27468
        Err(Error::NotSupported(Some(
            "Projection layers are not yet supported".to_string(),
        )))
    }

    /// <https://immersive-web.github.io/layers/#dom-xrwebglbinding-createquadlayer>
    fn CreateQuadLayer(&self, _: &XRQuadLayerInit) -> Fallible<DomRoot<XRQuadLayer>> {
        // https://github.com/servo/servo/issues/27493
        Err(Error::NotSupported(Some(
            "Quad layers are not yet supported".to_string(),
        )))
    }

    /// <https://immersive-web.github.io/layers/#dom-xrwebglbinding-createcylinderlayer>
    fn CreateCylinderLayer(&self, _: &XRCylinderLayerInit) -> Fallible<DomRoot<XRCylinderLayer>> {
        // https://github.com/servo/servo/issues/27493
        Err(Error::NotSupported(Some(
            "Cylinder layers are not yet supported".to_string(),
        )))
    }

    /// <https://immersive-web.github.io/layers/#dom-xrwebglbinding-createequirectlayer>
    fn CreateEquirectLayer(&self, _: &XREquirectLayerInit) -> Fallible<DomRoot<XREquirectLayer>> {
        // https://github.com/servo/servo/issues/27493
        Err(Error::NotSupported(Some(
            "Equirect layers are not yet supported".to_string(),
        )))
    }

    /// <https://immersive-web.github.io/layers/#dom-xrwebglbinding-createcubelayer>
    fn CreateCubeLayer(&self, _: &XRCubeLayerInit) -> Fallible<DomRoot<XRCubeLayer>> {
        // https://github.com/servo/servo/issues/27493
        Err(Error::NotSupported(Some(
            "Cube layers are not yet supported".to_string(),
        )))
    }

    /// <https://immersive-web.github.io/layers/#dom-xrwebglbinding-getsubimage>
    fn GetSubImage(
        &self,
        _: &XRCompositionLayer,
        _: &XRFrame,
        _: XREye,
    ) -> Fallible<DomRoot<XRWebGLSubImage>> {
        // https://github.com/servo/servo/issues/27468
        Err(Error::NotSupported(Some(
            "XRWebGLSubImage is not yet supported".to_string(),
        )))
    }

    /// <https://immersive-web.github.io/layers/#dom-xrwebglbinding-getviewsubimage>
    fn GetViewSubImage(
        &self,
        _: &XRProjectionLayer,
        _: &XRView,
    ) -> Fallible<DomRoot<XRWebGLSubImage>> {
        // https://github.com/servo/servo/issues/27468
        Err(Error::NotSupported(Some(
            "XRWebGLSubImage is not yet supported".to_string(),
        )))
    }

    /// <https://immersive-web.github.io/layers/#dom-xrwebglbinding-foveateboundtexture>
    fn FoveateBoundTexture(&self, _target: u32, _fixed_foveation: Finite<f32>) -> Fallible<()> {
        Err(Error::NotSupported(Some(
            "XR texture foveation is not yet supported".to_string(),
        )))
    }
}
