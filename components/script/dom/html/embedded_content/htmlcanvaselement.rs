/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::rc::Rc;

use bytes::Bytes;
use dom_struct::dom_struct;
use euclid::default::Size2D;
use html5ever::{LocalName, Prefix, local_name, ns};
use js::context::NoGC;
use js::error::throw_type_error;
use js::rust::{HandleObject, HandleValue};
use layout_api::HTMLCanvasData;
use pixels::{EncodedImageType, Snapshot};
use rustc_hash::FxHashMap;
use script_bindings::cell::{DomRefCell, Ref};
#[cfg(feature = "webgl")]
use script_bindings::reflector::DomObject;
use script_bindings::weakref::WeakRef;
use servo_base::Epoch;
#[cfg(feature = "webgl")]
use servo_canvas_traits::webgl::{GLContextAttributes, WebGLVersion};
use servo_constellation_traits::BlobImpl;
#[cfg(feature = "webgpu")]
use servo_constellation_traits::ScriptToConstellationMessage;
use servo_media::streams::MediaStreamType;
use servo_media::streams::registry::MediaStreamId;
use style::attr::AttrValue;
use webrender_api::ImageKey;

use crate::canvas_context::{CanvasContext, RenderingContext};
#[cfg(feature = "webgl")]
use crate::conversions::Convert;
use crate::dom::bindings::callback::{ExceptionHandling, RootedCallback, TracedCallback};
use crate::dom::bindings::codegen::Bindings::CanvasRenderingContext2DBinding::CanvasRenderingContext2DSettings;
use crate::dom::bindings::codegen::Bindings::HTMLCanvasElementBinding::{
    BlobCallback, HTMLCanvasElementMethods, RenderingContext as RootedRenderingContext,
};
use crate::dom::bindings::codegen::Bindings::MediaStreamBinding::MediaStreamMethods;
#[cfg(feature = "webgl")]
use crate::dom::bindings::codegen::Bindings::WebGLRenderingContextBinding::WebGLContextAttributes;
use crate::dom::bindings::codegen::UnionTypes::HTMLCanvasElementOrOffscreenCanvas as RootedHTMLCanvasElementOrOffscreenCanvas;
use crate::dom::bindings::conversions::ConversionResult;
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot, LayoutDom};
use crate::dom::bindings::str::{DOMString, USVString};
use crate::dom::blob::Blob;
use crate::dom::canvasrenderingcontext2d::CanvasRenderingContext2D;
use crate::dom::document::Document;
use crate::dom::element::attributes::storage::AttrRef;
use crate::dom::element::{AttributeMutation, Element};
use crate::dom::html::htmlelement::HTMLElement;
use crate::dom::imagebitmaprenderingcontext::ImageBitmapRenderingContext;
use crate::dom::mediastream::MediaStream;
use crate::dom::mediastreamtrack::MediaStreamTrack;
use crate::dom::node::virtualmethods::VirtualMethods;
use crate::dom::node::{Node, NodeDamage, NodeTraits};
use crate::dom::offscreencanvas::OffscreenCanvas;
use crate::dom::values::UNSIGNED_LONG_MAX;
#[cfg(feature = "webgl")]
use crate::dom::webgl::webgl2renderingcontext::WebGL2RenderingContext;
#[cfg(feature = "webgl")]
use crate::dom::webgl::webglrenderingcontext::WebGLRenderingContext;
#[cfg(feature = "webgpu")]
use crate::dom::webgpu::gpucanvascontext::GPUCanvasContext;

const DEFAULT_WIDTH: u32 = 300;
const DEFAULT_HEIGHT: u32 = 150;

/// <https://html.spec.whatwg.org/multipage/#htmlcanvaselement>
#[dom_struct]
pub(crate) struct HTMLCanvasElement {
    htmlelement: HTMLElement,

    /// <https://html.spec.whatwg.org/multipage/#concept-canvas-context-mode>
    context_mode: DomRefCell<Option<RenderingContext>>,

    /// This id along with [`Self::blob_callbacks`] are used to keep track of ongoing toBlob() calls.
    callback_id: Cell<u32>,

    /// This hashmap along with [`Self::callback_id`] are used to keep track of ongoing toBlob() calls.
    blob_callbacks: DomRefCell<FxHashMap<u32, TracedCallback<BlobCallback>>>,

    /// The [`ImageKey`] used to render this [`HTMLCanvasElement`] to the WebRender scene, if it
    /// has a `RenderingContext`, otherwise `None`. Note that this key is owned by the `RenderingContext`
    /// itself which will take care of cleaning it up.
    #[no_trace]
    image_key: Cell<Option<ImageKey>>,
}

impl HTMLCanvasElement {
    fn new_inherited(
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
    ) -> HTMLCanvasElement {
        HTMLCanvasElement {
            htmlelement: HTMLElement::new_inherited(local_name, prefix, document),
            context_mode: DomRefCell::new(None),
            callback_id: Cell::new(0),
            blob_callbacks: DomRefCell::new(FxHashMap::default()),
            image_key: Default::default(),
        }
    }

    pub(crate) fn new(
        cx: &mut js::context::JSContext,
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
        proto: Option<HandleObject>,
    ) -> DomRoot<HTMLCanvasElement> {
        Node::reflect_weak_referenceable_node_with_proto(
            cx,
            Rc::new(HTMLCanvasElement::new_inherited(
                local_name, prefix, document,
            )),
            document,
            proto,
        )
    }

    fn recreate_contexts_after_resize(&self) {
        if let Some(ref context) = *self.context_mode.borrow() {
            context.resize()
        }
    }

    pub(crate) fn get_size(&self) -> Size2D<u32> {
        Size2D::new(self.Width(), self.Height())
    }

    pub(crate) fn origin_is_clean(&self) -> bool {
        match *self.context_mode.borrow() {
            Some(ref context) => context.origin_is_clean(),
            _ => true,
        }
    }

    pub(crate) fn mark_as_dirty(&self) {
        if let Some(ref context) = *self.context_mode.borrow() {
            context.mark_as_dirty()
        }
    }

    pub(crate) fn set_natural_width(&self, cx: &mut js::context::JSContext, value: u32) {
        let value = if value > UNSIGNED_LONG_MAX {
            DEFAULT_WIDTH
        } else {
            value
        };
        self.upcast::<Element>()
            .set_attribute(cx, &html5ever::local_name!("width"), value.into());
    }

    pub(crate) fn set_natural_height(&self, cx: &mut js::context::JSContext, value: u32) {
        let value = if value > UNSIGNED_LONG_MAX {
            DEFAULT_HEIGHT
        } else {
            value
        };
        self.upcast::<Element>()
            .set_attribute(cx, &html5ever::local_name!("height"), value.into());
    }
}

impl LayoutDom<'_, HTMLCanvasElement> {
    pub(crate) fn data(self) -> HTMLCanvasData {
        let width_attr = self
            .upcast::<Element>()
            .get_attr_for_layout(&ns!(), &local_name!("width"));
        let height_attr = self
            .upcast::<Element>()
            .get_attr_for_layout(&ns!(), &local_name!("height"));
        HTMLCanvasData {
            image_key: self.unsafe_get().image_key.get(),
            width: width_attr.map_or(DEFAULT_WIDTH, |val| val.as_uint()),
            height: height_attr.map_or(DEFAULT_HEIGHT, |val| val.as_uint()),
        }
    }
}

impl HTMLCanvasElement {
    pub(crate) fn context(&self) -> Option<Ref<'_, RenderingContext>> {
        Ref::filter_map(self.context_mode.borrow(), |ctx| ctx.as_ref()).ok()
    }

    fn set_rendering_context(
        &self,
        no_gc: &NoGC,
        make_rendering_context: impl FnOnce() -> RenderingContext,
    ) {
        self.upcast::<Node>()
            .dirty(no_gc, NodeDamage::ContentOrHeritage);
        self.context_mode
            .safe_borrow_mut(no_gc)
            .replace(make_rendering_context());

        let Some(rendering_context) = &*self.context_mode.borrow() else {
            return;
        };

        let get_image_key = || self.owner_window().image_cache().get_image_key();
        let image_key = match rendering_context {
            RenderingContext::Placeholder(..) => None,
            RenderingContext::Context2d(..) => get_image_key(),
            RenderingContext::BitmapRenderer(..) => get_image_key(),
            #[cfg(feature = "webgl")]
            RenderingContext::WebGL(..) => get_image_key(),
            #[cfg(feature = "webgl")]
            RenderingContext::WebGL2(..) => get_image_key(),
            #[cfg(feature = "webgpu")]
            RenderingContext::WebGPU(..) => get_image_key(),
        };
        self.image_key.set(image_key);
        if let Some(image_key) = image_key {
            rendering_context.set_image_key(image_key);
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#2d-context-creation-algorithm>
    fn get_or_init_2d_context(
        &self,
        cx: &mut js::context::JSContext,
        options: HandleValue,
    ) -> Option<DomRoot<CanvasRenderingContext2D>> {
        if let Some(ctx) = self.context() {
            return match *ctx {
                RenderingContext::Context2d(ref ctx) => Some(DomRoot::from_ref(ctx)),
                _ => None,
            };
        }

        let window = self.owner_window();
        let size = self.get_size();

        // Step 1. Let settings be the result of converting options to the dictionary type
        // CanvasRenderingContext2DSettings. (This can throw an exception.)
        let settings = match CanvasRenderingContext2DSettings::new(cx, options) {
            Ok(ConversionResult::Success(settings)) => settings,
            Ok(ConversionResult::Failure(error)) => {
                throw_type_error(cx, &error);
                return None;
            },
            Err(()) => return None,
        };
        let context =
            CanvasRenderingContext2D::new(cx, window.as_global_scope(), self, size, &settings)?;
        self.set_rendering_context(cx.no_gc(), || {
            RenderingContext::Context2d(Dom::from_ref(&*context))
        });
        Some(context)
    }

    /// <https://html.spec.whatwg.org/multipage/#canvas-context-bitmaprenderer>
    fn get_or_init_bitmaprenderer_context(
        &self,
        cx: &mut js::context::JSContext,
    ) -> Option<DomRoot<ImageBitmapRenderingContext>> {
        // Return the same object as was returned the last time the method was
        // invoked with this same first argument.
        if let Some(ctx) = self.context() {
            return match *ctx {
                RenderingContext::BitmapRenderer(ref ctx) => Some(DomRoot::from_ref(ctx)),
                _ => None,
            };
        }

        // Step 1. Let context be the result of running the
        // ImageBitmapRenderingContext creation algorithm given this and
        // options.
        let canvas =
            RootedHTMLCanvasElementOrOffscreenCanvas::HTMLCanvasElement(DomRoot::from_ref(self));

        // Step 2. Set this's context mode to bitmaprenderer.
        let context = ImageBitmapRenderingContext::new(cx, &self.owner_global(), &canvas);
        self.set_rendering_context(cx.no_gc(), || {
            RenderingContext::BitmapRenderer(Dom::from_ref(&*context))
        });

        // Step 3. Return context.
        Some(context)
    }

    #[cfg(feature = "webgl")]
    fn get_or_init_webgl_context(
        &self,
        cx: &mut js::context::JSContext,
        options: HandleValue,
    ) -> Option<DomRoot<WebGLRenderingContext>> {
        if let Some(ctx) = self.context() {
            return match *ctx {
                RenderingContext::WebGL(ref ctx) => Some(DomRoot::from_ref(ctx)),
                _ => None,
            };
        }
        let global = self.global();
        let canvas =
            RootedHTMLCanvasElementOrOffscreenCanvas::HTMLCanvasElement(DomRoot::from_ref(self));
        let size = self.get_size();
        let attrs = Self::get_gl_attributes(cx, options)?;
        let context =
            WebGLRenderingContext::new(cx, &global, &canvas, WebGLVersion::WebGL1, size, attrs)?;
        self.set_rendering_context(cx.no_gc(), || {
            RenderingContext::WebGL(Dom::from_ref(&*context))
        });
        Some(context)
    }

    #[cfg(feature = "webgl")]
    fn get_or_init_webgl2_context(
        &self,
        cx: &mut js::context::JSContext,
        options: HandleValue,
    ) -> Option<DomRoot<WebGL2RenderingContext>> {
        if !WebGL2RenderingContext::is_webgl2_enabled(cx, self.global().reflector().get_jsobject())
        {
            return None;
        }
        if let Some(ctx) = self.context() {
            return match *ctx {
                RenderingContext::WebGL2(ref ctx) => Some(DomRoot::from_ref(ctx)),
                _ => None,
            };
        }
        let global = self.global();
        let canvas =
            RootedHTMLCanvasElementOrOffscreenCanvas::HTMLCanvasElement(DomRoot::from_ref(self));
        let size = self.get_size();
        let attrs = Self::get_gl_attributes(cx, options)?;
        let context = WebGL2RenderingContext::new(cx, &global, &canvas, size, attrs)?;
        self.set_rendering_context(cx.no_gc(), || {
            RenderingContext::WebGL2(Dom::from_ref(&*context))
        });
        Some(context)
    }

    #[cfg(feature = "webgpu")]
    fn get_or_init_webgpu_context(
        &self,
        cx: &mut js::context::JSContext,
    ) -> Option<DomRoot<GPUCanvasContext>> {
        use servo_base::generic_channel;

        if let Some(ctx) = self.context() {
            return match *ctx {
                RenderingContext::WebGPU(ref ctx) => Some(DomRoot::from_ref(ctx)),
                _ => None,
            };
        }
        let (sender, receiver) = generic_channel::channel().unwrap();
        let global_scope = self.owner_global();
        let _ = global_scope
            .script_to_constellation_chan()
            .send(ScriptToConstellationMessage::GetWebGPUChan(sender));
        receiver
            .recv()
            .expect("Failed to get WebGPU channel")
            .map(|channel| {
                let context = GPUCanvasContext::new(cx, &global_scope, self, channel);
                self.set_rendering_context(cx.no_gc(), || {
                    RenderingContext::WebGPU(Dom::from_ref(&*context))
                });
                context
            })
    }

    #[cfg(feature = "webgl")]
    fn get_gl_attributes(
        cx: &mut js::context::JSContext,
        options: HandleValue,
    ) -> Option<GLContextAttributes> {
        match WebGLContextAttributes::new(cx, options) {
            Ok(ConversionResult::Success(attrs)) => Some(attrs.convert()),
            Ok(ConversionResult::Failure(error)) => {
                throw_type_error(cx, &error);
                None
            },
            _ => {
                debug!("Unexpected error on conversion of WebGLContextAttributes");
                None
            },
        }
    }

    pub(crate) fn is_valid(&self) -> bool {
        self.Height() != 0 && self.Width() != 0
    }

    pub(crate) fn get_image_data(&self) -> Option<Snapshot> {
        match self.context_mode.borrow().as_ref() {
            Some(context) => context.get_image_data(),
            None => {
                let size = self.get_size();
                if size.is_empty() ||
                    pixels::compute_rgba8_byte_length_if_within_limit(
                        size.width as usize,
                        size.height as usize,
                    )
                    .is_none()
                {
                    None
                } else {
                    Some(Snapshot::cleared(size.cast()))
                }
            },
        }
    }

    fn maybe_quality(quality: HandleValue) -> Option<f64> {
        if quality.is_number() {
            Some(quality.to_number())
        } else {
            None
        }
    }

    pub(crate) fn update_rendering(&self, epoch: Epoch) -> Option<ImageKey> {
        let context = self.context()?;
        let image_key = self.image_key.get()?;
        let pending = match &*context {
            RenderingContext::Placeholder(..) => false,
            RenderingContext::Context2d(context) => context.update_rendering(epoch),
            RenderingContext::BitmapRenderer(context) => context.update_rendering(epoch),
            #[cfg(feature = "webgl")]
            RenderingContext::WebGL(context) => context.update_rendering(epoch),
            #[cfg(feature = "webgl")]
            RenderingContext::WebGL2(context) => context.base_context().update_rendering(epoch),
            #[cfg(feature = "webgpu")]
            RenderingContext::WebGPU(context) => context.update_rendering(epoch),
        };

        if pending {
            return Some(image_key);
        }
        None
    }
}

impl HTMLCanvasElementMethods<crate::DomTypeHolder> for HTMLCanvasElement {
    // https://html.spec.whatwg.org/multipage/#dom-canvas-width
    make_uint_getter!(Width, "width", DEFAULT_WIDTH);

    /// <https://html.spec.whatwg.org/multipage/#dom-canvas-width>
    fn SetWidth(&self, cx: &mut js::context::JSContext, value: u32) -> Fallible<()> {
        // > When setting the value of the width or height attribute, if the context mode of the canvas element
        // > is set to placeholder, the user agent must throw an "InvalidStateError" DOMException and leave the
        // > attribute's value unchanged.
        if let Some(RenderingContext::Placeholder(_)) = *self.context_mode.borrow() {
            return Err(Error::InvalidState(Some(
                "Canvas element's context mode is set to placeholder: Cannot set width".into(),
            )));
        }

        let value = if value > UNSIGNED_LONG_MAX {
            DEFAULT_WIDTH
        } else {
            value
        };
        self.upcast::<Element>()
            .set_attribute(cx, &html5ever::local_name!("width"), value.into());
        Ok(())
    }

    // https://html.spec.whatwg.org/multipage/#dom-canvas-height
    make_uint_getter!(Height, "height", DEFAULT_HEIGHT);

    /// <https://html.spec.whatwg.org/multipage/#dom-canvas-height>
    fn SetHeight(&self, cx: &mut js::context::JSContext, value: u32) -> Fallible<()> {
        // > When setting the value of the width or height attribute, if the context mode of the canvas element
        // > is set to placeholder, the user agent must throw an "InvalidStateError" DOMException and leave the
        // > attribute's value unchanged.
        if let Some(RenderingContext::Placeholder(_)) = *self.context_mode.borrow() {
            return Err(Error::InvalidState(Some(
                "Canvas element's context mode is set to placeholder: Cannot set height".into(),
            )));
        }

        let value = if value > UNSIGNED_LONG_MAX {
            DEFAULT_HEIGHT
        } else {
            value
        };
        self.upcast::<Element>()
            .set_attribute(cx, &html5ever::local_name!("height"), value.into());
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-canvas-getcontext>
    fn GetContext(
        &self,
        cx: &mut js::context::JSContext,
        id: DOMString,
        options: HandleValue,
    ) -> Fallible<Option<RootedRenderingContext>> {
        // Step 1. If options is not an object, then set options to null.
        let options = if options.get().is_object() {
            options
        } else {
            HandleValue::null()
        };

        // Always throw an InvalidState exception when the canvas is in Placeholder mode (See table in the spec).
        if let Some(RenderingContext::Placeholder(_)) = *self.context_mode.borrow() {
            return Err(Error::InvalidState(Some(
                "Canvas element's context mode is set to placeholder: Cannot get context".into(),
            )));
        }

        Ok(match &*id.str() {
            "2d" => self
                .get_or_init_2d_context(cx, options)
                .map(RootedRenderingContext::CanvasRenderingContext2D),
            "bitmaprenderer" => self
                .get_or_init_bitmaprenderer_context(cx)
                .map(RootedRenderingContext::ImageBitmapRenderingContext),
            #[cfg(feature = "webgl")]
            "webgl" | "experimental-webgl" => self
                .get_or_init_webgl_context(cx, options)
                .map(RootedRenderingContext::WebGLRenderingContext),
            #[cfg(feature = "webgl")]
            "webgl2" | "experimental-webgl2" => self
                .get_or_init_webgl2_context(cx, options)
                .map(RootedRenderingContext::WebGL2RenderingContext),
            #[cfg(feature = "webgpu")]
            "webgpu" => self
                .get_or_init_webgpu_context(cx)
                .map(RootedRenderingContext::GPUCanvasContext),
            _ => None,
        })
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-canvas-todataurl>
    fn ToDataURL(&self, mime_type: DOMString, quality: HandleValue) -> Fallible<USVString> {
        // Step 1: If this canvas element's bitmap's origin-clean flag is set to false,
        // then throw a "SecurityError" DOMException.
        if !self.origin_is_clean() {
            return Err(Error::Security(Some("Canvas bitmap is not clean".into())));
        }

        // Step 2: If this canvas element's bitmap has no pixels (i.e. either its
        // horizontal dimension or its vertical dimension is zero), then return the string
        // "data:,". (This is the shortest data: URL; it represents the empty string in a
        // text/plain resource.)
        if self.Width() == 0 || self.Height() == 0 {
            return Ok(USVString("data:,".into()));
        }

        // Step 3: Let file be a serialization of this canvas element's bitmap as a file,
        // passing type and quality if given.
        let Some(mut snapshot) = self.get_image_data() else {
            return Ok(USVString("data:,".into()));
        };

        let mut image_type = EncodedImageType::from(&mime_type.str() as &str);

        let mut url = format!("data:{};base64,", image_type.as_mime_type());

        let mut encoder = base64::write::EncoderStringWriter::from_consumer(
            &mut url,
            &base64::engine::general_purpose::STANDARD,
        );
        image_type.insert_quality_for_jpeg(Self::maybe_quality(quality));

        if snapshot
            .encode_for_mime_type(
                &image_type,
                &mut encoder,
                self.global().image_cache().codec(),
            )
            .is_err()
        {
            // Step 4. If file is null, then return "data:,".
            return Ok(USVString("data:,".into()));
        }

        // Step 5. Return a data: URL representing file. [RFC2397]
        encoder.into_inner();
        Ok(USVString(url))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-canvas-toblob>
    fn ToBlob(
        &self,
        callback: RootedCallback<BlobCallback>,
        mime_type: DOMString,
        quality: HandleValue,
    ) -> Fallible<()> {
        // Step 1.
        // If this canvas element's bitmap's origin-clean flag is set to false, then throw a
        // "SecurityError" DOMException.
        if !self.origin_is_clean() {
            return Err(Error::Security(Some("Canvas bitmap is not clean".into())));
        }

        // Step 2. Let result be null.
        // Step 3. If this canvas element's bitmap has pixels (i.e., neither its horizontal dimension
        // nor its vertical dimension is zero),
        // then set result to a copy of this canvas element's bitmap.
        let result = if self.Width() == 0 || self.Height() == 0 {
            None
        } else {
            self.get_image_data()
        };

        let this = Trusted::new(self);
        let callback_id = self.callback_id.get().wrapping_add(1);
        self.callback_id.set(callback_id);

        self.blob_callbacks
            .borrow_mut()
            .insert(callback_id, callback.to_traced());
        let quality = Self::maybe_quality(quality);
        let mut image_type = EncodedImageType::from(&mime_type.str() as &str);
        image_type.insert_quality_for_jpeg(quality);
        let image_codec = self.global().image_cache().codec();

        self.global()
            .task_manager()
            .canvas_blob_task_source()
            .queue(task!(to_blob: move |cx| {
                let this = this.root();
                let Some(callback) = &this.blob_callbacks.safe_borrow_mut(cx.no_gc()).remove(&callback_id) else {
                    return error!("Expected blob callback, but found none!");
                };

                let Some(mut snapshot) = result else {
                    let _ = callback.Call__(cx, None, ExceptionHandling::Report);
                    return;
                };

                // Step 4.1: If result is non-null, then set result to a serialization of
                // result as a file with type and quality if given.
                // Step 4.2: Queue an element task on the canvas blob serialization task
                // source given the canvas element to run these steps:
                let mut encoded: Vec<u8> = vec![];
                let blob_impl;
                let blob;
                let result = match snapshot.encode_for_mime_type(&image_type, &mut encoded, image_codec) {
                   Ok(..) => {
                       // Step 4.2.1: If result is non-null, then set result to a new Blob
                       // object, created in the relevant realm of this canvas element,
                       // representing result. [FILEAPI]
                       blob_impl = BlobImpl::new_from_bytes(Bytes::from_owner(encoded), image_type.as_mime_type().to_owned());
                       blob = Blob::new(cx, &this.global(), blob_impl);
                       Some(&*blob)
                   }
                   Err(..) => None,
                };

                // Step 4.2.2: Invoke callback with « result » and "report".
                let _ = callback.Call__(cx, result, ExceptionHandling::Report);
            }));

        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-canvas-transfercontroltooffscreen>
    fn TransferControlToOffscreen(
        &self,
        cx: &mut js::context::JSContext,
    ) -> Fallible<DomRoot<OffscreenCanvas>> {
        if self.context_mode.borrow().is_some() {
            // Step 1.
            // If this canvas element's context mode is not set to none, throw an "InvalidStateError" DOMException.
            return Err(Error::InvalidState(Some("Canvas element's context mode must not be set when transferring control to an offscreen canvas".into())));
        };

        // Step 2.
        // Let offscreenCanvas be a new OffscreenCanvas object with its width and height equal to the values of
        // the width and height content attributes of this canvas element.
        // Step 3.
        // Set the placeholder canvas element of offscreenCanvas to a weak reference to this canvas element.
        let offscreen_canvas = OffscreenCanvas::new(
            cx,
            &self.global(),
            None,
            self.Width().into(),
            self.Height().into(),
            Some(WeakRef::new(self)),
        );

        // Step 4. Set this canvas element's context mode to placeholder.
        self.set_rendering_context(cx.no_gc(), || {
            RenderingContext::Placeholder(offscreen_canvas.as_traced())
        });

        // Step 5. Return offscreenCanvas.
        Ok(offscreen_canvas)
    }

    /// <https://w3c.github.io/mediacapture-fromelement/#dom-htmlcanvaselement-capturestream>
    fn CaptureStream(
        &self,
        cx: &mut js::context::JSContext,
        _frame_request_rate: Option<Finite<f64>>,
    ) -> DomRoot<MediaStream> {
        let global = self.global();
        let stream = MediaStream::new(cx, &global);
        let track =
            MediaStreamTrack::new(cx, &global, MediaStreamId::new(), MediaStreamType::Video);
        stream.AddTrack(&track);
        stream
    }
}

impl VirtualMethods for HTMLCanvasElement {
    fn super_type(&self) -> Option<&dyn VirtualMethods> {
        Some(self.upcast::<HTMLElement>() as &dyn VirtualMethods)
    }

    fn attribute_mutated(
        &self,
        cx: &mut js::context::JSContext,
        attr: AttrRef<'_>,
        mutation: AttributeMutation,
    ) {
        self.super_type()
            .unwrap()
            .attribute_mutated(cx, attr, mutation);
        match attr.local_name() {
            &local_name!("width") | &local_name!("height") => {
                self.recreate_contexts_after_resize();
                self.upcast::<Node>().dirty(cx.no_gc(), NodeDamage::Other);
            },
            _ => {},
        };
    }

    fn attribute_affects_presentational_hints(&self, attr: AttrRef<'_>) -> bool {
        match attr.local_name() {
            &local_name!("width") | &local_name!("height") => true,
            _ => self
                .super_type()
                .unwrap()
                .attribute_affects_presentational_hints(attr),
        }
    }

    fn parse_plain_attribute(&self, name: &LocalName, value: DOMString) -> AttrValue {
        match *name {
            local_name!("width") => AttrValue::from_u32(value.into(), DEFAULT_WIDTH),
            local_name!("height") => AttrValue::from_u32(value.into(), DEFAULT_HEIGHT),
            _ => self
                .super_type()
                .unwrap()
                .parse_plain_attribute(name, value),
        }
    }
}

#[cfg(feature = "webgl")]
impl Convert<GLContextAttributes> for WebGLContextAttributes {
    fn convert(self) -> GLContextAttributes {
        GLContextAttributes {
            alpha: self.alpha,
            depth: self.depth,
            stencil: self.stencil,
            antialias: self.antialias,
            premultiplied_alpha: self.premultipliedAlpha,
            preserve_drawing_buffer: self.preserveDrawingBuffer,
        }
    }
}
