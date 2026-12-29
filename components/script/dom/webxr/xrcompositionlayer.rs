/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::codegen::GenericBindings::XRCompositionLayerBinding::XRCompositionLayerMethods;
use script_bindings::codegen::GenericBindings::XRWebGLBindingBinding::{
    XRLayerLayout, XRLayerQuality,
};
use script_bindings::num::Finite;
use webxr_api::LayerId;

use crate::dom::bindings::inheritance::Castable;
use crate::dom::webglrenderingcontext::WebGLRenderingContext;
use crate::dom::xrlayer::XRLayer;
use crate::dom::xrprojectionlayer::XRProjectionLayer;
use crate::dom::xrsession::XRSession;

#[dom_struct]
pub(crate) struct XRCompositionLayer {
    xr_layer: XRLayer,
    layout: XRLayerLayout,
    blend_texture_source_alpha: Cell<bool>,
    force_mono_presentation: Cell<bool>,
    opacity: Cell<f32>,
    mip_levels: u32,
    quality: Cell<XRLayerQuality>,
    needs_redraw: Cell<bool>,

    destroyed: Cell<bool>,
    is_static: bool,
}

impl XRCompositionLayer {
    // This constructor will be unused until at least XRProjectionLayer is fully implemented.
    #[expect(unused)]
    /// <https://immersive-web.github.io/layers/#initialize-a-composition-layer>
    pub(crate) fn new_inherited(
        session: &XRSession,
        context: &WebGLRenderingContext,
        layer_id: Option<LayerId>,
        layout: XRLayerLayout,
        mip_levels: u32,
        is_static: bool,
    ) -> Self {
        Self {
            xr_layer: XRLayer::new_inherited(session, context, layer_id),
            layout,
            blend_texture_source_alpha: Cell::new(true),
            force_mono_presentation: Cell::new(false),
            opacity: Cell::new(1.0),
            mip_levels,
            quality: Cell::new(XRLayerQuality::Default),
            needs_redraw: Cell::new(true),
            destroyed: Cell::new(false),
            is_static,
        }
    }

    pub(crate) fn is_destroyed(&self) -> bool {
        self.destroyed.get()
    }

    /// <https://immersive-web.github.io/layers/#destroy-the-resources-for-a-layer>
    fn destroy_resources(&self) {
        // - To destroy the resources for a layer with an XRCompositionLayer layer, the user agent MUST run the following steps:
        // - 1. For each opaque texture in any of layer’s colorTextures, depthStencilTextures,
        //      or motionVectorTextures arrays that exist, mark the texture for deletion
        //      as though deleteTexture had been called with the texture on layer’s context.
        //      This is an internal user-agent operation and MUST NOT generate an INVALID_OPERATION error.
        if let Some(layer_id) = self.xr_layer.layer_id() {
            self.xr_layer.session().with_session(|s| {
                s.destroy_layer(self.xr_layer.context_id().into(), layer_id);
            });
        }

        // TODO: Implement remaining steps once XRProjectionLayer is fully implemented
        // - 2. If layer is an XRProjectionLayer:
        if let Some(_projection_layer) = self.downcast::<XRProjectionLayer>() {
            // - 2.1 If layer’s colorTextures for secondary views is not null,
            //       for each opaque texture in that array, mark the texture for deletion in the same manner.

            // - 2.2 If layer’s depthStencilTextures for secondary views is not null,
            //       for each opaque texture in that array, mark the texture for deletion in the same manner.
        }

        // - 3. If layer has a colorTextures array, set it to an empty array.

        // - 4. If layer has a depthStencilTextures array, set it to an empty array.

        // - 5. If layer has a motionVectorTextures array, set it to an empty array.

        // - 6. If layer is an XRProjectionLayer, set its colorTextures for secondary views
        //      and depthStencilTextures for secondary views to empty arrays.

        // - 7. For each of layer’s underlying resources, once all GPU work queued
        //      before the resource was invalidated has completed and the XR Compositor
        //      no longer accesses the resource, the user agent MAY physically release it.
    }
}

impl XRCompositionLayerMethods<crate::DomTypeHolder> for XRCompositionLayer {
    /// <https://immersive-web.github.io/layers/#dom-xrcompositionlayer-layout>
    fn Layout(&self) -> XRLayerLayout {
        self.layout
    }

    /// <https://immersive-web.github.io/layers/#dom-xrcompositionlayer-blendtexturesourcealpha>
    fn BlendTextureSourceAlpha(&self) -> bool {
        self.blend_texture_source_alpha.get()
    }

    /// <https://immersive-web.github.io/layers/#dom-xrcompositionlayer-blendtexturesourcealpha>
    fn SetBlendTextureSourceAlpha(&self, value: bool) {
        // TODO: Signal the XR compositor when this changes
        self.blend_texture_source_alpha.set(value);
    }

    /// <https://immersive-web.github.io/layers/#dom-xrcompositionlayer-forcemonopresentation>
    fn ForceMonoPresentation(&self) -> bool {
        // - The forceMonoPresentation attribute forces the right eye to use the same layer configuration as the left eye.
        self.force_mono_presentation.get()
    }

    /// <https://immersive-web.github.io/layers/#dom-xrcompositionlayer-forcemonopresentation>
    fn SetForceMonoPresentation(&self, value: bool) {
        self.force_mono_presentation.set(value);
        // - TODO: This MUST send a signal to the XR Compositor to remove the stereo effect of this XRCompositionLayer.
        // - TODO: Setting this to true on a mono layer has no effect, except that the XR Compositor MUST NOT spatialize a layer
        //   whose allowSyntheticStereo is true.
    }

    /// <https://immersive-web.github.io/layers/#dom-xrcompositionlayer-opacity>
    fn Opacity(&self) -> Finite<f32> {
        Finite::wrap(self.opacity.get())
    }

    /// <https://immersive-web.github.io/layers/#dom-xrcompositionlayer-opacity>
    fn SetOpacity(&self, value: Finite<f32>) {
        // - Setting opacity to a value less than 0 will set it to 0
        //   and setting it to a value higher than 1.0 will set it to 1.0.
        self.opacity.set(value.clamp(0.0, 1.0))
    }

    /// <https://immersive-web.github.io/layers/#dom-xrcompositionlayer-miplevels>
    fn MipLevels(&self) -> u32 {
        self.mip_levels
    }

    /// <https://immersive-web.github.io/layers/#dom-xrcompositionlayer-quality>
    fn Quality(&self) -> XRLayerQuality {
        self.quality.get()
    }

    /// <https://immersive-web.github.io/layers/#dom-xrcompositionlayer-quality>
    fn SetQuality(&self, value: XRLayerQuality) {
        // TODO: Signal the XR compositor when this changes
        self.quality.set(value);
    }

    /// <https://immersive-web.github.io/layers/#dom-xrcompositionlayer-needsredraw>
    fn NeedsRedraw(&self) -> bool {
        self.needs_redraw.get()
    }

    /// <https://immersive-web.github.io/layers/#dom-xrcompositionlayer-destroy>
    fn Destroy(&self, cx: &mut JSContext) {
        // - 1. If layer’s destroyed is true, return.
        if self.destroyed.get() {
            return;
        }
        // - 2. Set layer’s destroyed to true.
        self.destroyed.set(true);
        // - 3. Run destroy the resources for a layer with layer.
        self.destroy_resources();
        // - 4. Let session be layer’s session.
        let session = self.xr_layer.session();

        // - 5. If session’s pending render state is null:
        if session.pending_render_state().is_none() {
            // - 5.1. If session’s active render state’s layers does not contain layer, return.
            if !session.active_render_state().has_layer(&self.xr_layer) {
                return;
            }
            // - 5.2. Set session’s pending render state to a copy of session’s active render state.
            session.set_pending_render_state(session.active_render_state().clone_object(cx));
        }

        // - 6. Let state be session’s pending render state.
        let state = session
            .pending_render_state()
            .expect("Failed to retrieve pending render state!");

        // - 7. If state’s layers is null or does not contain layer, return.
        if !state.has_layer(&self.xr_layer) {
            return;
        }

        // - 8. Set state’s layers to a new frozen array containing,
        //      in order, each entry in state’s layers other than layer.
        state.remove_layer(cx, &self.xr_layer);
    }
}
