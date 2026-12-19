/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;
use std::{cmp, ptr};

#[cfg(feature = "webgl_backtrace")]
use backtrace::Backtrace;
use bitflags::bitflags;
use dom_struct::dom_struct;
use euclid::default::{Point2D, Rect, Size2D};
use js::context::{JSContext, NoGC};
use js::conversions::ToJSValConvertible;
use js::jsapi::{JSObject, Type};
use js::jsval::{BooleanValue, DoubleValue, Int32Value, NullValue, ObjectValue, UInt32Value};
use js::rust::{CustomAutoRooterGuard, MutableHandleObject, MutableHandleValue};
use js::typedarray::{ArrayBufferView, Float32, Int32, TypedArrayElementCreator, Uint32};
use pixels::{self, Alpha, PixelFormat, Snapshot, SnapshotPixelFormat};
use script_bindings::cell::{DomRefCell, Ref, RefMut};
use script_bindings::reflector::{
    AssociatedMemory, Reflector, reflect_weak_referenceable_dom_object,
};
use serde::{Deserialize, Serialize};
use servo_base::generic_channel::GenericSharedMemory;
use servo_base::{Epoch, generic_channel};
use servo_canvas_traits::webgl::WebGLError::*;
use servo_canvas_traits::webgl::{
    AlphaTreatment, GLContextAttributes, GLLimits, GlType, Parameter, ParameterString,
    SizedDataType, TexComponentType, TexDataType, TexFormat, TexParameter, WebGLCommand,
    WebGLCommandBacktrace, WebGLContextId, WebGLError, WebGLFramebufferBindingRequest, WebGLMsg,
    WebGLMsgSender, WebGLProgramId, WebGLResult, WebGLSLVersion, WebGLVersion, YAxisTreatment,
    webgl_channel,
};
use servo_config::pref;
use webrender_api::ImageKey;

use crate::canvas_context::{CanvasContext, HTMLCanvasElementOrOffscreenCanvas};
#[cfg(feature = "webxr")]
use crate::dom::RootedPromise;
use crate::dom::bindings::buffer_source::{create_buffer_source, get_buffer_source_slice};
use crate::dom::bindings::codegen::Bindings::ANGLEInstancedArraysBinding::ANGLEInstancedArraysConstants;
use crate::dom::bindings::codegen::Bindings::EXTBlendMinmaxBinding::EXTBlendMinmaxConstants;
use crate::dom::bindings::codegen::Bindings::OESVertexArrayObjectBinding::OESVertexArrayObjectConstants;
use crate::dom::bindings::codegen::Bindings::WEBGLDebugRendererInfoBinding::WEBGLDebugRendererInfoConstants;
use crate::dom::bindings::codegen::Bindings::WebGL2RenderingContextBinding::WebGL2RenderingContextConstants;
use crate::dom::bindings::codegen::Bindings::WebGLRenderingContextBinding::{
    TexImageSource, WebGLContextAttributes, WebGLRenderingContextConstants as constants,
    WebGLRenderingContextMethods,
};
use crate::dom::bindings::codegen::UnionTypes::{
    ArrayBufferViewOrArrayBuffer, Float32ArrayOrUnrestrictedFloatSequence,
    HTMLCanvasElementOrOffscreenCanvas as RootedHTMLCanvasElementOrOffscreenCanvas,
    Int32ArrayOrLongSequence,
};
use crate::dom::bindings::conversions::DerivedFrom;
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{DomOnceCell, DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::event::{Event, EventBubbles, EventCancelable};
use crate::dom::globalscope::GlobalScope;
#[cfg(feature = "webxr")]
use crate::dom::promise::Promise;
use crate::dom::webgl::extensions::WebGLExtensions;
use crate::dom::webgl::validations::WebGLValidator;
use crate::dom::webgl::validations::tex_image_2d::{
    CommonCompressedTexImage2DValidatorResult, CommonTexImage2DValidator,
    CommonTexImage2DValidatorResult, CompressedTexImage2DValidator,
    CompressedTexSubImage2DValidator, TexImage2DValidator, TexImage2DValidatorResult,
};
use crate::dom::webgl::validations::types::TexImageTarget;
use crate::dom::webgl::vertexarrayobject::{VertexAttribData, VertexAttribPointerKind};
use crate::dom::webgl::webglactiveinfo::WebGLActiveInfo;
use crate::dom::webgl::webglbuffer::WebGLBuffer;
use crate::dom::webgl::webglcontextevent::WebGLContextEvent;
use crate::dom::webgl::webglframebuffer::{
    CompleteForRendering, WebGLFramebuffer, WebGLFramebufferAttachmentRoot,
};
use crate::dom::webgl::webglobject::WebGLObject;
use crate::dom::webgl::webglprogram::WebGLProgram;
use crate::dom::webgl::webglrenderbuffer::WebGLRenderbuffer;
use crate::dom::webgl::webglshader::WebGLShader;
use crate::dom::webgl::webglshaderprecisionformat::WebGLShaderPrecisionFormat;
use crate::dom::webgl::webgltexture::{TexParameterValue, WebGLTexture};
use crate::dom::webgl::webgluniformlocation::WebGLUniformLocation;
use crate::dom::webgl::webglvertexarrayobject::WebGLVertexArrayObject;
use crate::dom::webgl::webglvertexarrayobjectoes::WebGLVertexArrayObjectOES;
use crate::dom::window::Window;

fn has_invalid_blend_constants(arg1: u32, arg2: u32) -> bool {
    match (arg1, arg2) {
        (constants::CONSTANT_COLOR, constants::CONSTANT_ALPHA) => true,
        (constants::ONE_MINUS_CONSTANT_COLOR, constants::ONE_MINUS_CONSTANT_ALPHA) => true,
        (constants::ONE_MINUS_CONSTANT_COLOR, constants::CONSTANT_ALPHA) => true,
        (constants::CONSTANT_COLOR, constants::ONE_MINUS_CONSTANT_ALPHA) => true,
        (_, _) => false,
    }
}

/// The WebGL view of the stencil state for one face, compared on every draw by
/// `validate_stencil_settings`. The GL thread tracks the masks but not the refs, and reading
/// them back would need a synchronous round trip per draw, so the values passed from JS live
/// here.
#[derive(Clone, Copy, JSTraceable, MallocSizeOf)]
struct StencilState {
    write_mask: u32,
    func_ref: i32,
    func_mask: u32,
}

/// <https://registry.khronos.org/OpenGL-Refpages/es2.0/xhtml/glStencilMask.xml>
/// write_mask: The initial value is all 1's.
/// <https://registry.khronos.org/OpenGL-Refpages/es2.0/xhtml/glStencilFunc.xml>
/// func_ref: The initial value is 0.
/// func_mask: The initial value is all 1's.
impl Default for StencilState {
    fn default() -> Self {
        Self {
            write_mask: u32::MAX,
            func_ref: 0,
            func_mask: u32::MAX,
        }
    }
}

impl StencilState {
    /// <https://registry.khronos.org/webgl/specs/latest/1.0/#STENCIL_SEPARATE_LIMIT>
    fn disagrees_with(&self, other: &Self) -> bool {
        // > maxStencilValue is ((1 << s) - 1),
        // > where s is the number of stencil bits in the draw framebuffer.
        // Every WebGL stencil format has 8 stencil bits.
        const MAX_STENCIL_VALUE: u32 = u8::MAX as u32;

        // > (STENCIL_WRITEMASK & maxStencilValue) != (STENCIL_BACK_WRITEMASK & maxStencilValue)
        // > (as specified by stencilMaskSeparate for the mask parameter associated with
        // > the FRONT and BACK values of face, respectively)
        if (self.write_mask & MAX_STENCIL_VALUE) != (other.write_mask & MAX_STENCIL_VALUE) {
            return true;
        }
        // > (STENCIL_VALUE_MASK & maxStencilValue) != (STENCIL_BACK_VALUE_MASK & maxStencilValue)
        // > (as specified by stencilFuncSeparate for the mask parameter associated with
        // > the FRONT and BACK values of face, respectively)
        if (self.func_mask & MAX_STENCIL_VALUE) != (other.func_mask & MAX_STENCIL_VALUE) {
            return true;
        }

        // > clamp(STENCIL_REF, 0, maxStencilValue) != clamp(STENCIL_BACK_REF, 0, maxStencilValue)
        // > (as specified by stencilFuncSeparate for the ref parameter associated with
        // > the FRONT and BACK values of face, respectively)
        self.func_ref.clamp(0, MAX_STENCIL_VALUE as i32) !=
            other.func_ref.clamp(0, MAX_STENCIL_VALUE as i32)
    }
}

fn is_stencil_func(func: u32) -> bool {
    matches!(
        func,
        constants::NEVER |
            constants::LESS |
            constants::EQUAL |
            constants::LEQUAL |
            constants::GREATER |
            constants::NOTEQUAL |
            constants::GEQUAL |
            constants::ALWAYS
    )
}

fn is_stencil_face(face: u32) -> bool {
    matches!(
        face,
        constants::FRONT | constants::BACK | constants::FRONT_AND_BACK
    )
}

pub(crate) fn uniform_get<T, F>(triple: (&WebGLRenderingContext, WebGLProgramId, i32), f: F) -> T
where
    F: FnOnce(WebGLProgramId, i32, generic_channel::GenericSender<T>) -> WebGLCommand,
    T: for<'de> Deserialize<'de> + Serialize,
{
    let (sender, receiver) = webgl_channel().unwrap();
    triple.0.send_command(f(triple.1, triple.2, sender));
    receiver.recv().unwrap()
}

pub(crate) fn uniform_typed<T>(
    cx: &mut JSContext,
    value: &[T::Element],
    mut retval: MutableHandleValue,
) where
    T: TypedArrayElementCreator + 'static,
{
    rooted!(&in(cx) let mut rval = ptr::null_mut::<JSObject>());
    create_buffer_source::<T>(cx, value, rval.handle_mut()).unwrap();
    retval.set(ObjectValue(rval.get()));
}

/// Set of bitflags for texture unpacking (texImage2d, etc...)
#[derive(Clone, Copy, JSTraceable, MallocSizeOf)]
pub(crate) struct TextureUnpacking(u8);

bitflags! {
    impl TextureUnpacking: u8 {
        const FLIP_Y_AXIS = 0x01;
        const PREMULTIPLY_ALPHA = 0x02;
        const CONVERT_COLORSPACE = 0x04;
    }
}

/// WebGL 2 `UNPACK_*` pixel store state that selects a block of client memory.
#[derive(Clone, Copy, Default, JSTraceable, MallocSizeOf, PartialEq)]
pub(crate) struct UnpackLayout {
    pub(crate) row_length: u32,
    pub(crate) image_height: u32,
    pub(crate) skip_pixels: u32,
    pub(crate) skip_rows: u32,
    pub(crate) skip_images: u32,
}

#[derive(Clone, Copy, Debug, JSTraceable, MallocSizeOf)]
pub(crate) enum VertexAttrib {
    Float(f32, f32, f32, f32),
    Int(i32, i32, i32, i32),
    Uint(u32, u32, u32, u32),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Operation {
    Fallible,
    Infallible,
}

#[derive(JSTraceable, MallocSizeOf)]
struct DroppableWebGLRenderingContext {
    #[no_trace]
    webgl_sender: WebGLMsgSender,
}

impl Drop for DroppableWebGLRenderingContext {
    fn drop(&mut self) {
        let _ = self.webgl_sender.send_remove();
    }
}

#[dom_struct]
pub(crate) struct WebGLRenderingContext {
    reflector_: Reflector<AssociatedMemory>,
    #[no_trace]
    webgl_version: WebGLVersion,
    #[no_trace]
    glsl_version: WebGLSLVersion,
    #[ignore_malloc_size_of = "Defined in surfman"]
    #[no_trace]
    limits: GLLimits,
    canvas: HTMLCanvasElementOrOffscreenCanvas,
    #[ignore_malloc_size_of = "Defined in servo_canvas_traits"]
    #[no_trace]
    last_error: Cell<Option<WebGLError>>,
    texture_packing_alignment: Cell<u8>,
    texture_unpacking_settings: Cell<TextureUnpacking>,
    // TODO(nox): Should be Cell<u8>.
    texture_unpacking_alignment: Cell<u32>,
    texture_unpack_layout: Cell<UnpackLayout>,
    bound_draw_framebuffer: MutNullableDom<WebGLFramebuffer>,
    // TODO(mmatyas): This was introduced in WebGL2, but listed here because it's used by
    // Textures and Renderbuffers, but such WebGLObjects have access only to the GL1 context.
    bound_read_framebuffer: MutNullableDom<WebGLFramebuffer>,
    bound_renderbuffer: MutNullableDom<WebGLRenderbuffer>,
    bound_buffer_array: MutNullableDom<WebGLBuffer>,
    current_program: MutNullableDom<WebGLProgram>,
    current_vertex_attribs: DomRefCell<Box<[VertexAttrib]>>,
    current_scissor: Cell<(i32, i32, u32, u32)>,
    current_clear_color: Cell<(f32, f32, f32, f32)>,
    front_stencil_state: Cell<StencilState>,
    back_stencil_state: Cell<StencilState>,
    default_framebuffer_has_stencil: bool,
    #[no_trace]
    size: Cell<Size2D<u32>>,
    extension_manager: WebGLExtensions,
    capabilities: Capabilities,
    default_vao: DomOnceCell<WebGLVertexArrayObjectOES>,
    current_vao: MutNullableDom<WebGLVertexArrayObjectOES>,
    default_vao_webgl2: DomOnceCell<WebGLVertexArrayObject>,
    current_vao_webgl2: MutNullableDom<WebGLVertexArrayObject>,
    textures: Textures,
    #[no_trace]
    api_type: GlType,
    droppable: DroppableWebGLRenderingContext,
}

impl WebGLRenderingContext {
    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub(crate) fn new_inherited(
        global: &GlobalScope,
        canvas: HTMLCanvasElementOrOffscreenCanvas,
        webgl_version: WebGLVersion,
        size: Size2D<u32>,
        attrs: GLContextAttributes,
    ) -> Result<WebGLRenderingContext, String> {
        if pref!(webgl_testing_context_creation_error) {
            return Err("WebGL context creation error forced by pref `webgl.testing.context_creation_error`".into());
        }

        let webgl_chan = match global.webgl_chan() {
            Some(chan) => chan,
            None => return Err("WebGL initialization failed early on".into()),
        };
        let webview_id = match global.webview_id() {
            Some(webview_id) => webview_id,
            None => return Err("WebGL initialization failed: no WebViewId".into()),
        };

        let (sender, receiver) = webgl_channel().unwrap();
        let default_framebuffer_has_stencil = attrs.stencil;
        webgl_chan
            .send(WebGLMsg::CreateContext(
                webview_id.into(),
                webgl_version,
                size,
                attrs,
                sender,
            ))
            .unwrap();
        let result = receiver.recv().unwrap();
        result.map(|ctx_data| {
            let max_combined_texture_image_units = ctx_data.limits.max_combined_texture_image_units;
            let max_vertex_attribs = ctx_data.limits.max_vertex_attribs as usize;
            Self {
                reflector_: Reflector::new(),
                webgl_version,
                glsl_version: ctx_data.glsl_version,
                limits: ctx_data.limits,
                canvas,
                last_error: Cell::new(None),
                texture_packing_alignment: Cell::new(4),
                texture_unpacking_settings: Cell::new(TextureUnpacking::CONVERT_COLORSPACE),
                texture_unpacking_alignment: Cell::new(4),
                texture_unpack_layout: Cell::default(),
                bound_draw_framebuffer: MutNullableDom::new(None),
                bound_read_framebuffer: MutNullableDom::new(None),
                bound_buffer_array: MutNullableDom::new(None),
                bound_renderbuffer: MutNullableDom::new(None),
                current_program: MutNullableDom::new(None),
                current_vertex_attribs: DomRefCell::new(
                    vec![VertexAttrib::Float(0f32, 0f32, 0f32, 1f32); max_vertex_attribs].into(),
                ),
                current_scissor: Cell::new((0, 0, size.width, size.height)),
                size: Cell::new(ctx_data.size),
                current_clear_color: Cell::new((0.0, 0.0, 0.0, 0.0)),
                front_stencil_state: Cell::new(StencilState::default()),
                back_stencil_state: Cell::new(StencilState::default()),
                default_framebuffer_has_stencil,
                extension_manager: WebGLExtensions::new(
                    webgl_version,
                    ctx_data.api_type,
                    ctx_data.glsl_version,
                    ctx_data.gl_version,
                ),
                capabilities: Default::default(),
                default_vao: Default::default(),
                current_vao: Default::default(),
                default_vao_webgl2: Default::default(),
                current_vao_webgl2: Default::default(),
                textures: Textures::new(max_combined_texture_image_units),
                api_type: ctx_data.api_type,
                droppable: DroppableWebGLRenderingContext {
                    webgl_sender: ctx_data.sender,
                },
            }
        })
    }

    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        canvas: &RootedHTMLCanvasElementOrOffscreenCanvas,
        webgl_version: WebGLVersion,
        size: Size2D<u32>,
        attrs: GLContextAttributes,
    ) -> Option<DomRoot<WebGLRenderingContext>> {
        match WebGLRenderingContext::new_inherited(
            global,
            HTMLCanvasElementOrOffscreenCanvas::from(canvas),
            webgl_version,
            size,
            attrs,
        ) {
            Ok(ctx) => Some(reflect_weak_referenceable_dom_object(
                cx,
                Rc::new(ctx),
                global,
            )),
            Err(msg) => {
                error!("Couldn't create WebGLRenderingContext: {}", msg);
                let event = WebGLContextEvent::new(
                    cx,
                    global,
                    atom!("webglcontextcreationerror"),
                    EventBubbles::DoesNotBubble,
                    EventCancelable::Cancelable,
                    DOMString::from(msg),
                );
                match canvas {
                    RootedHTMLCanvasElementOrOffscreenCanvas::HTMLCanvasElement(canvas) => {
                        event.upcast::<Event>().fire(cx, canvas.upcast());
                    },
                    RootedHTMLCanvasElementOrOffscreenCanvas::OffscreenCanvas(canvas) => {
                        event.upcast::<Event>().fire(cx, canvas.upcast());
                    },
                }
                None
            },
        }
    }

    pub(crate) fn set_image_key(&self, image_key: ImageKey) {
        self.droppable.webgl_sender.set_image_key(image_key);
    }

    pub(crate) fn update_rendering(&self, canvas_epoch: Epoch) -> bool {
        if !self.onscreen() {
            return false;
        }

        let global = self.global();
        let Some(window) = global.downcast::<Window>() else {
            return false;
        };

        window
            .webgl_chan()
            .expect("Where's the WebGL channel?")
            .send(WebGLMsg::SwapBuffers(
                vec![self.context_id()],
                Some(canvas_epoch),
                0, /* time */
            ))
            .is_ok()
    }

    pub(crate) fn webgl_version(&self) -> WebGLVersion {
        self.webgl_version
    }

    pub(crate) fn api_type(&self) -> GlType {
        self.api_type
    }

    pub(crate) fn limits(&self) -> &GLLimits {
        &self.limits
    }

    pub(crate) fn texture_unpacking_alignment(&self) -> u32 {
        self.texture_unpacking_alignment.get()
    }

    pub(crate) fn texture_unpack_layout(&self) -> UnpackLayout {
        self.texture_unpack_layout.get()
    }

    pub(crate) fn set_texture_unpack_layout(&self, layout: UnpackLayout) {
        self.texture_unpack_layout.set(layout);
    }

    /// Copies a `width` x `height` x `depth` block of `cpp`-byte pixels out of `data` under the
    /// unpack layout, as rows padded to the unpack alignment; `None` depth is a 2D upload.
    /// Generates `INVALID_OPERATION` when the block does not fit.
    pub(crate) fn unpack_block<'a>(
        &self,
        data: &'a [u8],
        width: u32,
        height: u32,
        depth: Option<u32>,
        cpp: u32,
    ) -> Result<Cow<'a, [u8]>, ()> {
        let mut layout = self.texture_unpack_layout.get();
        if depth.is_none() {
            layout.image_height = 0;
            layout.skip_images = 0;
        }
        if layout == UnpackLayout::default() {
            return Ok(Cow::Borrowed(data));
        }
        // <https://registry.khronos.org/webgl/specs/latest/2.0/#PIXEL_STORE_PARAM_CONSTRAINTS>
        let data_store_width = if layout.row_length > 0 {
            layout.row_length
        } else {
            width
        };
        let data_store_height = if layout.image_height > 0 {
            layout.image_height
        } else {
            height
        };
        if layout.skip_pixels + width > data_store_width ||
            (depth.is_some() && layout.skip_rows + height > data_store_height)
        {
            self.webgl_error(InvalidOperation);
            return Err(());
        }
        let depth = depth.unwrap_or(1);
        if width == 0 || height == 0 || depth == 0 {
            return Ok(Cow::Borrowed(&[]));
        }

        let alignment = self.texture_unpacking_alignment.get() as usize;
        let align = |bytes: usize| bytes.div_ceil(alignment).checked_mul(alignment);
        let (width, height, depth, cpp) = (
            width as usize,
            height as usize,
            depth as usize,
            cpp as usize,
        );
        let row_pixels = if layout.row_length > 0 {
            layout.row_length as usize
        } else {
            width
        };
        let image_rows = if layout.image_height > 0 {
            layout.image_height as usize
        } else {
            height
        };
        let row_bytes = width * cpp;
        // The layout values are bounded only by `i32::MAX`, so the source offsets can overflow.
        let source = (|| {
            let src_stride = align(row_pixels.checked_mul(cpp)?)?;
            let src_image = src_stride.checked_mul(image_rows)?;
            let start = (layout.skip_images as usize)
                .checked_mul(src_image)?
                .checked_add((layout.skip_rows as usize).checked_mul(src_stride)?)?
                .checked_add((layout.skip_pixels as usize).checked_mul(cpp)?)?;
            let required = start
                .checked_add((depth - 1).checked_mul(src_image)?)?
                .checked_add((height - 1).checked_mul(src_stride)?)?
                .checked_add(row_bytes)?;
            (required <= data.len()).then_some((src_stride, src_image, start, align(row_bytes)?))
        })();
        let Some((src_stride, src_image, start, dst_stride)) = source else {
            self.webgl_error(InvalidOperation);
            return Err(());
        };

        let mut block = vec![0; dst_stride * height * depth];
        for image in 0..depth {
            for row in 0..height {
                let src = start + image * src_image + row * src_stride;
                let dst = (image * height + row) * dst_stride;
                block[dst..dst + row_bytes].copy_from_slice(&data[src..src + row_bytes]);
            }
        }
        Ok(Cow::Owned(block))
    }

    pub(crate) fn bound_draw_framebuffer(&self) -> Option<DomRoot<WebGLFramebuffer>> {
        self.bound_draw_framebuffer.get()
    }

    pub(crate) fn current_vao(&self, cx: &mut JSContext) -> DomRoot<WebGLVertexArrayObjectOES> {
        self.current_vao.or_init(|| {
            DomRoot::from_ref(
                self.default_vao
                    .init_once(|| WebGLVertexArrayObjectOES::new(cx, self, None)),
            )
        })
    }

    pub(crate) fn current_vao_webgl2(&self, cx: &mut JSContext) -> DomRoot<WebGLVertexArrayObject> {
        self.current_vao_webgl2.or_init(|| {
            DomRoot::from_ref(
                self.default_vao_webgl2
                    .init_once(|| WebGLVertexArrayObject::new(cx, self, None)),
            )
        })
    }

    pub(crate) fn current_vertex_attribs(&self) -> RefMut<'_, Box<[VertexAttrib]>> {
        self.current_vertex_attribs.borrow_mut()
    }

    #[inline]
    pub(crate) fn sender(&self) -> &WebGLMsgSender {
        &self.droppable.webgl_sender
    }

    #[inline]
    pub(crate) fn send_with_fallibility(&self, command: WebGLCommand, fallibility: Operation) {
        let result = self
            .droppable
            .webgl_sender
            .send(command, capture_webgl_backtrace());
        if matches!(fallibility, Operation::Infallible) {
            result.expect("Operation failed");
        }
    }

    #[inline]
    pub(crate) fn send_command(&self, command: WebGLCommand) {
        self.send_with_fallibility(command, Operation::Infallible);
    }

    pub(crate) fn send_command_ignored(&self, command: WebGLCommand) {
        self.send_with_fallibility(command, Operation::Fallible);
    }

    #[track_caller]
    pub(crate) fn webgl_error(&self, err: WebGLError) {
        // TODO(emilio): Add useful debug messages to this
        warn!(
            "WebGL error: {:?}, previous error was {:?}, caller: {}",
            err,
            self.last_error.get(),
            std::panic::Location::caller()
        );

        // If an error has been detected no further errors must be
        // recorded until `getError` has been called
        if self.last_error.get().is_none() {
            self.last_error.set(Some(err));
        }
    }

    // Helper function for validating framebuffer completeness in
    // calls touching the framebuffer.  From the GLES 2.0.25 spec,
    // page 119:
    //
    //    "Effects of Framebuffer Completeness on Framebuffer
    //     Operations
    //
    //     If the currently bound framebuffer is not framebuffer
    //     complete, then it is an error to attempt to use the
    //     framebuffer for writing or reading. This means that
    //     rendering commands such as DrawArrays and DrawElements, as
    //     well as commands that read the framebuffer such as
    //     ReadPixels and CopyTexSubImage, will generate the error
    //     INVALID_FRAMEBUFFER_OPERATION if called while the
    //     framebuffer is not framebuffer complete."
    //
    // The WebGL spec mentions a couple more operations that trigger
    // this: clear() and getParameter(IMPLEMENTATION_COLOR_READ_*).
    pub(crate) fn validate_framebuffer(&self) -> WebGLResult<()> {
        match self.bound_draw_framebuffer.get() {
            Some(fb) => match fb.check_status_for_rendering() {
                CompleteForRendering::Complete => Ok(()),
                CompleteForRendering::Incomplete => Err(InvalidFramebufferOperation),
            },
            None => Ok(()),
        }
    }

    /// Updates the front and/or back stencil state.
    /// `face` must have been validated with `is_stencil_face`.
    fn update_stencil_face(&self, face: u32, update: impl Fn(&mut StencilState)) {
        let apply = |face_state: &Cell<StencilState>| {
            let mut state = face_state.get();
            update(&mut state);
            face_state.set(state);
        };
        match face {
            constants::FRONT => apply(&self.front_stencil_state),
            constants::BACK => apply(&self.back_stencil_state),
            constants::FRONT_AND_BACK => {
                apply(&self.front_stencil_state);
                apply(&self.back_stencil_state);
            },
            _ => debug_assert!(false, "stencil face {face:#x} should have been validated"),
        }
    }

    /// Rejects a draw when the front and back stencil state disagree and the draw framebuffer
    /// actually has a stencil buffer.
    ///
    /// <https://registry.khronos.org/webgl/specs/latest/1.0/#STENCIL_SEPARATE_LIMIT>
    fn validate_stencil_settings(&self) -> WebGLResult<()> {
        if !self.capabilities.is_enabled(constants::STENCIL_TEST)? {
            return Ok(());
        }

        let has_stencil = self
            .bound_draw_framebuffer
            .get()
            .map_or(self.default_framebuffer_has_stencil, |framebuffer| {
                framebuffer.has_stencil_attachment()
            });
        // > (When no stencil bits are present, these checks always pass.)
        if !has_stencil {
            return Ok(());
        }

        // > In the WebGL API, if stencil testing is enabled
        // > and the currently bound framebuffer has a stencil buffer,
        // > then it is illegal to draw while any of the following cases are true.
        // > Doing so will generate an INVALID_OPERATION error.
        if self
            .front_stencil_state
            .get()
            .disagrees_with(&self.back_stencil_state.get())
        {
            return Err(InvalidOperation);
        }

        Ok(())
    }

    /// Validates the bound framebuffer for an operation that reads its color; returns
    /// `INVALID_OPERATION` when the framebuffer has no color attachment.
    ///
    /// <https://registry.khronos.org/webgl/specs/latest/1.0/#READING_FROM_MISSING_ATTACHMENT>
    pub(crate) fn validate_read_framebuffer(&self) -> WebGLResult<()> {
        self.validate_framebuffer()?;
        match self.bound_draw_framebuffer.get() {
            Some(framebuffer) if !framebuffer.has_color_attachment() => Err(InvalidOperation),
            _ => Ok(()),
        }
    }

    pub(crate) fn validate_ownership<T>(&self, object: &T) -> WebGLResult<()>
    where
        T: DerivedFrom<WebGLObject>,
    {
        let Some(context) = object.upcast().context() else {
            return Err(WebGLError::InvalidOperation);
        };
        if self != &*context {
            return Err(WebGLError::InvalidOperation);
        }
        Ok(())
    }

    pub(crate) fn with_location<F>(&self, location: Option<&WebGLUniformLocation>, f: F)
    where
        F: FnOnce(&WebGLUniformLocation) -> WebGLResult<()>,
    {
        let location = match location {
            Some(loc) => loc,
            None => return,
        };
        match self.current_program.get() {
            Some(ref program)
                if program.id() == location.program_id() &&
                    program.link_generation() == location.link_generation() => {},
            _ => return self.webgl_error(InvalidOperation),
        }
        if let Err(error) = f(location) {
            self.webgl_error(error);
        }
    }

    pub(crate) fn textures(&self) -> &Textures {
        &self.textures
    }

    fn tex_parameter(&self, target: u32, param: u32, value: TexParameterValue) {
        let texture_slot = match self
            .textures
            .active_texture_slot(target, self.webgl_version())
        {
            Ok(texture_slot) => texture_slot,
            Err(error) => return self.webgl_error(error),
        };
        let Some(texture) = texture_slot.get() else {
            return self.webgl_error(InvalidOperation);
        };

        if !self
            .extension_manager
            .is_get_tex_parameter_name_enabled(param)
        {
            return self.webgl_error(InvalidEnum);
        }

        if let Err(error) = texture.tex_parameter(param, value) {
            return self.webgl_error(error);
        }

        // Validate non filterable TEXTURE_2D data_types
        if target != constants::TEXTURE_2D {
            return;
        }

        let target = TexImageTarget::Texture2D;
        if let Some(info) = texture.image_info_for_target(&target, 0) {
            self.validate_filterable_texture(
                &texture,
                target,
                0,
                info.internal_format(),
                Size2D::new(info.width(), info.height()),
                info.data_type().unwrap_or(TexDataType::UnsignedByte),
            );
        }
    }

    fn vertex_attrib(&self, indx: u32, x: f32, y: f32, z: f32, w: f32) {
        if indx >= self.limits.max_vertex_attribs {
            return self.webgl_error(InvalidValue);
        }

        self.current_vertex_attribs.borrow_mut()[indx as usize] = VertexAttrib::Float(x, y, z, w);

        self.send_command(WebGLCommand::VertexAttrib(indx, x, y, z, w));
    }

    pub(crate) fn get_current_framebuffer_size(&self) -> Option<(i32, i32)> {
        match self.bound_draw_framebuffer.get() {
            Some(fb) => fb.size(),

            // The window system framebuffer is bound
            None => Some((self.DrawingBufferWidth(), self.DrawingBufferHeight())),
        }
    }

    pub(crate) fn get_texture_packing_alignment(&self) -> u8 {
        self.texture_packing_alignment.get()
    }

    pub(crate) fn get_current_unpack_state(
        &self,
        premultiplied: Alpha,
    ) -> (Option<AlphaTreatment>, YAxisTreatment) {
        let settings = self.texture_unpacking_settings.get();
        let dest_premultiplied = settings.contains(TextureUnpacking::PREMULTIPLY_ALPHA);

        let alpha_treatment = match (premultiplied, dest_premultiplied) {
            (Alpha::Premultiplied, false) => Some(AlphaTreatment::Unmultiply),
            (Alpha::NotPremultiplied, true) => Some(AlphaTreatment::Premultiply),
            _ => None,
        };

        let y_axis_treatment = if settings.contains(TextureUnpacking::FLIP_Y_AXIS) {
            YAxisTreatment::Flipped
        } else {
            YAxisTreatment::AsIs
        };

        (alpha_treatment, y_axis_treatment)
    }

    // LINEAR filtering may be forbidden when using WebGL extensions.
    /// <https://www.khronos.org/registry/webgl/extensions/OES_texture_float_linear/>
    fn validate_filterable_texture(
        &self,
        texture: &WebGLTexture,
        target: TexImageTarget,
        level: u32,
        internal_format: TexFormat,
        size: Size2D<u32>,
        data_type: TexDataType,
    ) -> bool {
        if self
            .extension_manager
            .is_filterable(data_type.as_gl_constant()) ||
            !texture.is_using_linear_filtering()
        {
            return true;
        }

        // Handle validation failed: LINEAR filtering not valid for this texture
        // WebGL Conformance tests expect to fallback to [0, 0, 0, 255] RGBA UNSIGNED_BYTE
        let data_type = TexDataType::UnsignedByte;
        let expected_byte_length = size.area() * 4;
        let mut pixels = vec![0u8; expected_byte_length as usize];
        for rgba8 in pixels.chunks_mut(4) {
            rgba8[3] = 255u8;
        }

        // TODO(nox): AFAICT here we construct a RGBA8 array and then we
        // convert it to whatever actual format we need, we should probably
        // construct the desired format from the start.
        self.tex_image_2d(
            texture,
            target,
            data_type,
            internal_format,
            internal_format.to_unsized(),
            level,
            0,
            1,
            size,
            TexSource::Pixels(TexPixels::new(
                GenericSharedMemory::from_vec(pixels),
                size,
                PixelFormat::RGBA8,
                None,
                YAxisTreatment::AsIs,
            )),
        );

        false
    }

    fn validate_stencil_actions(&self, action: u32) -> bool {
        matches!(
            action,
            0 | constants::KEEP |
                constants::REPLACE |
                constants::INCR |
                constants::DECR |
                constants::INVERT |
                constants::INCR_WRAP |
                constants::DECR_WRAP
        )
    }

    pub(crate) fn get_image_pixels(
        &self,
        no_gc: &NoGC,
        source: TexImageSource,
    ) -> Fallible<Option<TexPixels>> {
        Ok(Some(match source {
            TexImageSource::ImageBitmap(bitmap) => {
                if !bitmap.origin_is_clean() {
                    return Err(Error::Security(None));
                }

                let Some(snapshot) = bitmap.bitmap_data().clone() else {
                    return Ok(None);
                };

                let snapshot = snapshot.into_shared();
                let size = snapshot.size().cast();
                let format = match snapshot.format() {
                    SnapshotPixelFormat::RGBA => PixelFormat::RGBA8,
                    SnapshotPixelFormat::BGRA => PixelFormat::BGRA8,
                };

                // If the TexImageSource is an ImageBitmap, the values of
                // UNPACK_FLIP_Y, UNPACK_PREMULTIPLY_ALPHA, and
                // UNPACK_COLORSPACE_CONVERSION are to be ignored.
                // Set alpha and y_axis treatment parameters such that no
                // conversions will be made.
                // <https://registry.khronos.org/webgl/specs/latest/1.0/#6.10>
                TexPixels::new(
                    snapshot.shared_memory(),
                    size,
                    format,
                    None,
                    YAxisTreatment::AsIs,
                )
            },
            TexImageSource::ImageData(image_data) => {
                let (alpha_treatment, y_axis_treatment) =
                    self.get_current_unpack_state(Alpha::NotPremultiplied);

                TexPixels::new(
                    image_data.to_shared_memory(no_gc),
                    image_data.get_size(),
                    PixelFormat::RGBA8,
                    alpha_treatment,
                    y_axis_treatment,
                )
            },
            TexImageSource::HTMLImageElement(image) => {
                // `same_origin` is false for an image that has not loaded yet.
                if !image.is_usable().is_ok_and(|usable| usable) {
                    return Ok(None);
                }

                if !image.same_origin(&self.global().origin()) {
                    return Err(Error::Security(None));
                }

                // Vector images are not currently supported here and there are
                // some open questions in the specification about how to handle them:
                // See https://github.com/KhronosGroup/WebGL/issues/1503
                let Some(snapshot) = image.get_raster_image_data() else {
                    return Ok(None);
                };

                let snapshot = snapshot.into_shared();
                let size = snapshot.size().cast();
                let format: PixelFormat = match snapshot.format() {
                    SnapshotPixelFormat::RGBA => PixelFormat::RGBA8,
                    SnapshotPixelFormat::BGRA => PixelFormat::BGRA8,
                };

                let (alpha_treatment, y_axis_treatment) =
                    self.get_current_unpack_state(snapshot.alpha_mode().alpha());

                TexPixels::new(
                    snapshot.shared_memory(),
                    size,
                    format,
                    alpha_treatment,
                    y_axis_treatment,
                )
            },
            // TODO(emilio): Getting canvas data is implemented in CanvasRenderingContext2D,
            // but we need to refactor it moving it to `HTMLCanvasElement` and support
            // WebGLContext (probably via GetPixels()).
            TexImageSource::HTMLCanvasElement(canvas) => {
                if !canvas.origin_is_clean() {
                    return Err(Error::Security(None));
                }

                let Some(snapshot) = canvas.get_image_data() else {
                    return Ok(None);
                };

                let snapshot = snapshot.into_shared();
                let size = snapshot.size().cast();
                let format = match snapshot.format() {
                    SnapshotPixelFormat::RGBA => PixelFormat::RGBA8,
                    SnapshotPixelFormat::BGRA => PixelFormat::BGRA8,
                };

                let (alpha_treatment, y_axis_treatment) =
                    self.get_current_unpack_state(snapshot.alpha_mode().alpha());

                TexPixels::new(
                    snapshot.shared_memory(),
                    size,
                    format,
                    alpha_treatment,
                    y_axis_treatment,
                )
            },
            TexImageSource::OffscreenCanvas(canvas) => {
                if !canvas.origin_is_clean() {
                    return Err(Error::Security(Some("Source is not origin-clean".into())));
                }

                let Some(snapshot) = canvas.get_image_data() else {
                    return Ok(None);
                };

                let snapshot = snapshot.into_shared();
                let size = snapshot.size().cast();
                let format = match snapshot.format() {
                    SnapshotPixelFormat::RGBA => PixelFormat::RGBA8,
                    SnapshotPixelFormat::BGRA => PixelFormat::BGRA8,
                };

                let (alpha_treatment, y_axis_treatment) =
                    self.get_current_unpack_state(snapshot.alpha_mode().alpha());

                TexPixels::new(
                    snapshot.shared_memory(),
                    size,
                    format,
                    alpha_treatment,
                    y_axis_treatment,
                )
            },
            TexImageSource::HTMLVideoElement(video) => {
                if !video.origin_is_clean() {
                    return Err(Error::Security(None));
                }

                let Some(snapshot) = video.get_current_frame_data() else {
                    return Ok(None);
                };

                let snapshot = snapshot.into_shared();
                let size = snapshot.size().cast();
                let format: PixelFormat = match snapshot.format() {
                    SnapshotPixelFormat::RGBA => PixelFormat::RGBA8,
                    SnapshotPixelFormat::BGRA => PixelFormat::BGRA8,
                };

                let (alpha_treatment, y_axis_treatment) =
                    self.get_current_unpack_state(snapshot.alpha_mode().alpha());

                TexPixels::new(
                    snapshot.shared_memory(),
                    size,
                    format,
                    alpha_treatment,
                    y_axis_treatment,
                )
            },
        }))
    }

    // TODO(emilio): Move this logic to a validator.
    pub(crate) fn validate_tex_image_2d_data(
        &self,
        width: u32,
        height: u32,
        format: TexFormat,
        data_type: TexDataType,
        unpacking_alignment: u32,
        data: Option<&ArrayBufferView>,
    ) -> Result<u32, ()> {
        let element_size = data_type.element_size();
        let components_per_element = data_type.components_per_element();
        let components = format.components();

        // If data is non-null, the type of pixels must match the type of the
        // data to be read.
        // If it is UNSIGNED_BYTE, a Uint8Array must be supplied;
        // if it is UNSIGNED_SHORT_5_6_5, UNSIGNED_SHORT_4_4_4_4,
        // or UNSIGNED_SHORT_5_5_5_1, a Uint16Array must be supplied.
        // or FLOAT, a Float32Array must be supplied.
        // If the types do not match, an INVALID_OPERATION error is generated.
        let data_type_matches = data.as_ref().is_none_or(|buffer| {
            Some(data_type.sized_data_type()) ==
                array_buffer_type_to_sized_type(buffer.get_array_type()) &&
                data_type.required_webgl_version() <= self.webgl_version()
        });

        if !data_type_matches {
            self.webgl_error(InvalidOperation);
            return Err(());
        }

        // NOTE: width and height are positive or zero due to validate()
        if height == 0 {
            Ok(0)
        } else {
            // We need to be careful here to not count unpack
            // alignment at the end of the image, otherwise (for
            // example) passing a single byte for uploading a 1x1
            // GL_ALPHA/GL_UNSIGNED_BYTE texture would throw an error.
            let cpp = element_size * components / components_per_element;
            let stride = (width * cpp + unpacking_alignment - 1) & !(unpacking_alignment - 1);
            Ok(stride * (height - 1) + width * cpp)
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn tex_image_2d(
        &self,
        texture: &WebGLTexture,
        target: TexImageTarget,
        data_type: TexDataType,
        internal_format: TexFormat,
        format: TexFormat,
        level: u32,
        _border: u32,
        unpacking_alignment: u32,
        size: Size2D<u32>,
        source: TexSource,
    ) {
        // TexImage2D depth is always equal to 1.
        if let Err(error) = texture.initialize(
            target,
            size.width,
            size.height,
            1,
            internal_format,
            level,
            Some(data_type),
        ) {
            self.webgl_error(error);
        }

        let internal_format = self
            .extension_manager
            .get_effective_tex_internal_format(internal_format, data_type.as_gl_constant());

        let effective_data_type = self
            .extension_manager
            .effective_type(data_type.as_gl_constant());

        match source {
            TexSource::Pixels(pixels) => {
                // TODO(emilio): convert colorspace if requested.
                self.send_command(WebGLCommand::TexImage2D {
                    target: target.as_gl_constant(),
                    level,
                    internal_format,
                    size,
                    format,
                    data_type,
                    effective_data_type,
                    unpacking_alignment,
                    alpha_treatment: pixels.alpha_treatment,
                    y_axis_treatment: pixels.y_axis_treatment,
                    pixel_format: pixels.pixel_format,
                    data: pixels.data.into(),
                });
            },
            TexSource::BufferOffset(offset) => {
                self.send_command(WebGLCommand::TexImage2DPBO {
                    target: target.as_gl_constant(),
                    level,
                    internal_format,
                    size,
                    format,
                    effective_data_type,
                    unpacking_alignment,
                    offset,
                });
            },
        }

        if let Some(fb) = self.bound_draw_framebuffer.get() {
            fb.invalidate_texture(texture);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tex_sub_image_2d(
        &self,
        texture: DomRoot<WebGLTexture>,
        target: TexImageTarget,
        level: u32,
        xoffset: i32,
        yoffset: i32,
        format: TexFormat,
        data_type: TexDataType,
        unpacking_alignment: u32,
        pixels: TexPixels,
    ) {
        // We have already validated level
        let image_info = match texture.image_info_for_target(&target, level) {
            Some(info) => info,
            None => return self.webgl_error(InvalidOperation),
        };

        // GL_INVALID_VALUE is generated if:
        //   - xoffset or yoffset is less than 0
        //   - x offset plus the width is greater than the texture width
        //   - y offset plus the height is greater than the texture height
        if xoffset < 0 ||
            (xoffset as u32 + pixels.size().width) > image_info.width() ||
            yoffset < 0 ||
            (yoffset as u32 + pixels.size().height) > image_info.height()
        {
            return self.webgl_error(InvalidValue);
        }

        // See https://www.khronos.org/registry/webgl/specs/latest/2.0/#5.1.6
        if self.webgl_version() == WebGLVersion::WebGL1 &&
            data_type != image_info.data_type().unwrap()
        {
            return self.webgl_error(InvalidOperation);
        }

        // GL_INVALID_OPERATION is generated if type is not valid for the image's
        // internal format.
        if !image_info
            .internal_format()
            .compatible_data_types()
            .contains(&data_type)
        {
            return self.webgl_error(InvalidOperation);
        }

        let effective_data_type = self
            .extension_manager
            .effective_type(data_type.as_gl_constant());

        // TODO(emilio): convert colorspace if requested.
        self.send_command(WebGLCommand::TexSubImage2D {
            target: target.as_gl_constant(),
            level,
            xoffset,
            yoffset,
            size: pixels.size(),
            format,
            data_type,
            effective_data_type,
            unpacking_alignment,
            alpha_treatment: pixels.alpha_treatment,
            y_axis_treatment: pixels.y_axis_treatment,
            pixel_format: pixels.pixel_format,
            data: pixels.data.into(),
        });
    }

    /// Validates the call and uploads the block of `pixels` at `source_origin` to the validated
    /// region at `offset`. `pixels` must have packed rows, as a `TexImageSource` gives.
    pub(crate) fn upload_tex_sub_image_2d(
        &self,
        validator: TexImage2DValidator,
        offset: Point2D<i32>,
        source_origin: Point2D<u32>,
        pixels: TexPixels,
    ) {
        let TexImage2DValidatorResult {
            texture,
            target,
            width,
            height,
            level,
            internal_format,
            format,
            data_type,
            ..
        } = match validator.validate() {
            Ok(result) => result,
            Err(_) => return, // NB: The validator sets the correct error for us.
        };

        // The internal format comes from the texture, so only INVALID_OPERATION applies.
        if self
            .validate_tex_image_source_format(internal_format, data_type)
            .is_err()
        {
            return self.webgl_error(InvalidOperation);
        }

        let Some(pixels) = pixels.sub_rect(source_origin, Size2D::new(width, height)) else {
            self.webgl_error(InvalidOperation);
            return;
        };

        // UNPACK_ALIGNMENT does not apply to TexImageSource uploads, whose rows are packed.
        self.tex_sub_image_2d(
            texture, target, level, offset.x, offset.y, format, data_type, 1, pixels,
        );
    }

    /// Checks the internal format and type of a `TexImageSource` upload against the WebGL 2 table;
    /// returns the error to generate for a pair outside it. WebGL 1 uploads always pass.
    pub(crate) fn validate_tex_image_source_format(
        &self,
        internal_format: TexFormat,
        data_type: TexDataType,
    ) -> WebGLResult<()> {
        if self.webgl_version() == WebGLVersion::WebGL1 {
            return Ok(());
        }
        match internal_format.tex_image_source_data_types() {
            None => Err(InvalidValue),
            Some(data_types) if !data_types.contains(&data_type) => Err(InvalidOperation),
            Some(_) => Ok(()),
        }
    }

    fn get_gl_extensions(&self) -> String {
        let (sender, receiver) = webgl_channel().unwrap();
        self.send_command(WebGLCommand::GetExtensions(sender));
        receiver.recv().unwrap()
    }

    // https://www.khronos.org/registry/webgl/extensions/ANGLE_instanced_arrays/
    pub(crate) fn draw_arrays_instanced(
        &self,
        cx: &mut JSContext,
        mode: u32,
        first: i32,
        count: i32,
        primcount: i32,
    ) -> WebGLResult<()> {
        match mode {
            constants::POINTS |
            constants::LINE_STRIP |
            constants::LINE_LOOP |
            constants::LINES |
            constants::TRIANGLE_STRIP |
            constants::TRIANGLE_FAN |
            constants::TRIANGLES => {},
            _ => {
                return Err(InvalidEnum);
            },
        }
        if first < 0 || count < 0 || primcount < 0 {
            return Err(InvalidValue);
        }

        let current_program = self.current_program.get().ok_or(InvalidOperation)?;

        let required_len = if count > 0 {
            first
                .checked_add(count)
                .map(|len| len as u32)
                .ok_or(InvalidOperation)?
        } else {
            0
        };

        match self.webgl_version() {
            WebGLVersion::WebGL1 => self.current_vao(cx).validate_for_draw(
                required_len,
                primcount as u32,
                &current_program.active_attribs(),
            )?,
            WebGLVersion::WebGL2 => self.current_vao_webgl2(cx).validate_for_draw(
                required_len,
                primcount as u32,
                &current_program.active_attribs(),
            )?,
        };

        self.validate_framebuffer()?;
        self.validate_stencil_settings()?;

        if count == 0 || primcount == 0 {
            return Ok(());
        }

        self.send_command(if primcount == 1 {
            WebGLCommand::DrawArrays { mode, first, count }
        } else {
            WebGLCommand::DrawArraysInstanced {
                mode,
                first,
                count,
                primcount,
            }
        });
        self.mark_as_dirty();
        Ok(())
    }

    // https://www.khronos.org/registry/webgl/extensions/ANGLE_instanced_arrays/
    pub(crate) fn draw_elements_instanced(
        &self,
        cx: &mut JSContext,
        mode: u32,
        count: i32,
        type_: u32,
        offset: i64,
        primcount: i32,
    ) -> WebGLResult<()> {
        match mode {
            constants::POINTS |
            constants::LINE_STRIP |
            constants::LINE_LOOP |
            constants::LINES |
            constants::TRIANGLE_STRIP |
            constants::TRIANGLE_FAN |
            constants::TRIANGLES => {},
            _ => {
                return Err(InvalidEnum);
            },
        }
        if count < 0 || offset < 0 || primcount < 0 {
            return Err(InvalidValue);
        }
        let type_size = match type_ {
            constants::UNSIGNED_BYTE => 1,
            constants::UNSIGNED_SHORT => 2,
            constants::UNSIGNED_INT => match self.webgl_version() {
                WebGLVersion::WebGL1 if self.extension_manager.is_element_index_uint_enabled() => 4,
                WebGLVersion::WebGL2 => 4,
                _ => return Err(InvalidEnum),
            },
            _ => return Err(InvalidEnum),
        };
        if offset % type_size != 0 {
            return Err(InvalidOperation);
        }

        let current_program = self.current_program.get().ok_or(InvalidOperation)?;
        let array_buffer = match self.webgl_version() {
            WebGLVersion::WebGL1 => self.current_vao(cx).element_array_buffer().get(),
            WebGLVersion::WebGL2 => self.current_vao_webgl2(cx).element_array_buffer().get(),
        }
        .ok_or(InvalidOperation)?;

        if count > 0 && primcount > 0 {
            // This operation cannot overflow in u64 and we know all those values are nonnegative.
            let val = offset as u64 + (count as u64 * type_size as u64);
            if val > array_buffer.capacity() as u64 {
                return Err(InvalidOperation);
            }
        }

        // TODO(nox): Pass the correct number of vertices required.
        match self.webgl_version() {
            WebGLVersion::WebGL1 => self.current_vao(cx).validate_for_draw(
                0,
                primcount as u32,
                &current_program.active_attribs(),
            )?,
            WebGLVersion::WebGL2 => self.current_vao_webgl2(cx).validate_for_draw(
                0,
                primcount as u32,
                &current_program.active_attribs(),
            )?,
        };

        self.validate_framebuffer()?;
        self.validate_stencil_settings()?;

        if count == 0 || primcount == 0 {
            return Ok(());
        }

        let offset = offset as u32;
        self.send_command(if primcount == 1 {
            WebGLCommand::DrawElements {
                mode,
                count,
                type_,
                offset,
            }
        } else {
            WebGLCommand::DrawElementsInstanced {
                mode,
                count,
                type_,
                offset,
                primcount,
            }
        });
        self.mark_as_dirty();
        Ok(())
    }

    pub(crate) fn vertex_attrib_divisor(&self, cx: &mut JSContext, index: u32, divisor: u32) {
        if index >= self.limits.max_vertex_attribs {
            return self.webgl_error(InvalidValue);
        }

        match self.webgl_version() {
            WebGLVersion::WebGL1 => self.current_vao(cx).vertex_attrib_divisor(index, divisor),
            WebGLVersion::WebGL2 => self
                .current_vao_webgl2(cx)
                .vertex_attrib_divisor(index, divisor),
        };
        self.send_command(WebGLCommand::VertexAttribDivisor { index, divisor });
    }

    pub(crate) fn array_buffer(&self) -> Option<DomRoot<WebGLBuffer>> {
        self.bound_buffer_array.get()
    }

    pub(crate) fn array_buffer_slot(&self) -> &MutNullableDom<WebGLBuffer> {
        &self.bound_buffer_array
    }

    pub(crate) fn bound_buffer(
        &self,
        cx: &mut JSContext,
        target: u32,
    ) -> WebGLResult<Option<DomRoot<WebGLBuffer>>> {
        match target {
            constants::ARRAY_BUFFER => Ok(self.bound_buffer_array.get()),
            constants::ELEMENT_ARRAY_BUFFER => {
                Ok(self.current_vao(cx).element_array_buffer().get())
            },
            _ => Err(WebGLError::InvalidEnum),
        }
    }

    pub(crate) fn buffer_usage(&self, usage: u32) -> WebGLResult<u32> {
        match usage {
            constants::STREAM_DRAW | constants::STATIC_DRAW | constants::DYNAMIC_DRAW => Ok(usage),
            _ => Err(WebGLError::InvalidEnum),
        }
    }

    pub(crate) fn create_vertex_array(
        &self,
        cx: &mut JSContext,
    ) -> Option<DomRoot<WebGLVertexArrayObjectOES>> {
        let (sender, receiver) = webgl_channel().unwrap();
        self.send_command(WebGLCommand::CreateVertexArray(sender));
        receiver
            .recv()
            .unwrap()
            .map(|id| WebGLVertexArrayObjectOES::new(cx, self, Some(id)))
    }

    pub(crate) fn create_vertex_array_webgl2(
        &self,
        cx: &mut JSContext,
    ) -> Option<DomRoot<WebGLVertexArrayObject>> {
        let (sender, receiver) = webgl_channel().unwrap();
        self.send_command(WebGLCommand::CreateVertexArray(sender));
        receiver
            .recv()
            .unwrap()
            .map(|id| WebGLVertexArrayObject::new(cx, self, Some(id)))
    }

    pub(crate) fn delete_vertex_array(
        &self,
        cx: &mut JSContext,
        vao: Option<&WebGLVertexArrayObjectOES>,
    ) {
        if let Some(vao) = vao {
            if let Err(error) = self.validate_ownership(vao) {
                return self.webgl_error(error);
            }
            // The default vertex array has no id and should never be passed around.
            assert!(vao.id().is_some());
            if vao.is_deleted() {
                return;
            }
            if vao == &*self.current_vao(cx) {
                // Setting it to None will make self.current_vao() reset it to the default one
                // next time it is called.
                self.current_vao.set(None);
                self.send_command(WebGLCommand::BindVertexArray(None));
            }
            vao.delete(Operation::Infallible);
        }
    }

    pub(crate) fn delete_vertex_array_webgl2(
        &self,
        cx: &mut JSContext,
        vao: Option<&WebGLVertexArrayObject>,
    ) {
        if let Some(vao) = vao {
            if let Err(error) = self.validate_ownership(vao) {
                return self.webgl_error(error);
            }
            // The default vertex array has no id and should never be passed around.
            assert!(vao.id().is_some());
            if vao.is_deleted() {
                return;
            }
            if vao == &*self.current_vao_webgl2(cx) {
                // Setting it to None will make self.current_vao() reset it to the default one
                // next time it is called.
                self.current_vao_webgl2.set(None);
                self.send_command(WebGLCommand::BindVertexArray(None));
            }
            vao.delete(Operation::Infallible);
        }
    }

    pub(crate) fn is_vertex_array(&self, vao: Option<&WebGLVertexArrayObjectOES>) -> bool {
        vao.is_some_and(|vao| {
            // The default vertex array has no id and should never be passed around.
            assert!(vao.id().is_some());
            self.validate_ownership(vao).is_ok() && vao.ever_bound() && !vao.is_deleted()
        })
    }

    pub(crate) fn is_vertex_array_webgl2(&self, vao: Option<&WebGLVertexArrayObject>) -> bool {
        vao.is_some_and(|vao| {
            // The default vertex array has no id and should never be passed around.
            assert!(vao.id().is_some());
            self.validate_ownership(vao).is_ok() && vao.ever_bound() && !vao.is_deleted()
        })
    }

    pub(crate) fn bind_vertex_array(&self, vao: Option<&WebGLVertexArrayObjectOES>) {
        if let Some(vao) = vao {
            // The default vertex array has no id and should never be passed around.
            assert!(vao.id().is_some());
            if let Err(error) = self.validate_ownership(vao) {
                return self.webgl_error(error);
            }
            if vao.is_deleted() {
                return self.webgl_error(InvalidOperation);
            }
            vao.set_ever_bound();
        }
        self.send_command(WebGLCommand::BindVertexArray(vao.and_then(|vao| vao.id())));
        // Setting it to None will make self.current_vao() reset it to the default one
        // next time it is called.
        self.current_vao.set(vao);
    }

    pub(crate) fn bind_vertex_array_webgl2(&self, vao: Option<&WebGLVertexArrayObject>) {
        if let Some(vao) = vao {
            // The default vertex array has no id and should never be passed around.
            assert!(vao.id().is_some());
            if let Err(error) = self.validate_ownership(vao) {
                return self.webgl_error(error);
            }
            if vao.is_deleted() {
                return self.webgl_error(InvalidOperation);
            }
            vao.set_ever_bound();
        }
        self.send_command(WebGLCommand::BindVertexArray(vao.and_then(|vao| vao.id())));
        // Setting it to None will make self.current_vao() reset it to the default one
        // next time it is called.
        self.current_vao_webgl2.set(vao);
    }

    fn validate_blend_mode(&self, mode: u32) -> WebGLResult<()> {
        match mode {
            constants::FUNC_ADD | constants::FUNC_SUBTRACT | constants::FUNC_REVERSE_SUBTRACT => {
                Ok(())
            },
            EXTBlendMinmaxConstants::MIN_EXT | EXTBlendMinmaxConstants::MAX_EXT
                if self.extension_manager.is_blend_minmax_enabled() =>
            {
                Ok(())
            },
            _ => Err(InvalidEnum),
        }
    }

    pub(crate) fn initialize_framebuffer(&self, clear_bits: u32) {
        if clear_bits == 0 {
            return;
        }
        self.send_command(WebGLCommand::InitializeFramebuffer {
            color: clear_bits & constants::COLOR_BUFFER_BIT != 0,
            depth: clear_bits & constants::DEPTH_BUFFER_BIT != 0,
            stencil: clear_bits & constants::STENCIL_BUFFER_BIT != 0,
        });
    }

    pub(crate) fn extension_manager(&self) -> &WebGLExtensions {
        &self.extension_manager
    }

    pub(crate) fn buffer_data(
        &self,
        no_gc: &NoGC,
        target: u32,
        data: Option<ArrayBufferViewOrArrayBuffer>,
        usage: u32,
        bound_buffer: Option<DomRoot<WebGLBuffer>>,
    ) {
        let Some(data) = data else {
            return self.webgl_error(InvalidValue);
        };
        let Some(bound_buffer) = bound_buffer else {
            return self.webgl_error(InvalidOperation);
        };

        let data = get_buffer_source_slice(&data, no_gc);
        if let Err(error) = bound_buffer.buffer_data(target, data, usage) {
            self.webgl_error(error);
        }
    }

    pub(crate) fn buffer_data_(
        &self,
        target: u32,
        size: i64,
        usage: u32,
        bound_buffer: Option<DomRoot<WebGLBuffer>>,
    ) {
        let Some(bound_buffer) = bound_buffer else {
            return self.webgl_error(InvalidOperation);
        };

        if size < 0 {
            return self.webgl_error(InvalidValue);
        }

        // FIXME: Allocating a buffer based on user-requested size is
        // not great, but we don't have a fallible allocation to try.
        let data = vec![0u8; size as usize];
        if let Err(error) = bound_buffer.buffer_data(target, &data, usage) {
            self.webgl_error(error);
        }
    }

    pub(crate) fn buffer_sub_data(
        &self,
        no_gc: &NoGC,
        target: u32,
        offset: i64,
        data: ArrayBufferViewOrArrayBuffer,
        bound_buffer: Option<DomRoot<WebGLBuffer>>,
    ) {
        let Some(bound_buffer) = bound_buffer else {
            return self.webgl_error(InvalidOperation);
        };

        if offset < 0 {
            return self.webgl_error(InvalidValue);
        }

        let data = get_buffer_source_slice(&data, no_gc);
        if (offset as u64) + data.len() as u64 > bound_buffer.capacity() as u64 {
            return self.webgl_error(InvalidValue);
        }
        let (sender, receiver) = generic_channel::channel().unwrap();
        self.send_command(WebGLCommand::BufferSubData(
            target,
            offset as isize,
            receiver,
        ));
        let buffer = GenericSharedMemory::from_bytes(data);
        sender.send(buffer).unwrap();
    }

    pub(crate) fn bind_buffer_maybe(
        &self,
        slot: &MutNullableDom<WebGLBuffer>,
        target: u32,
        buffer: Option<&WebGLBuffer>,
    ) {
        if let Some(buffer) = buffer {
            if let Err(error) = self.validate_ownership(buffer) {
                return self.webgl_error(error);
            }

            if buffer.is_marked_for_deletion() {
                return self.webgl_error(InvalidOperation);
            }
            if let Err(error) = buffer.set_target_maybe(target) {
                return self.webgl_error(error);
            }
            buffer.increment_attached_counter();
        }

        self.send_command(WebGLCommand::BindBuffer(target, buffer.map(|b| b.id())));
        if let Some(old) = slot.get() {
            old.decrement_attached_counter(Operation::Infallible);
        }

        slot.set(buffer);
    }

    pub(crate) fn current_program(&self) -> Option<DomRoot<WebGLProgram>> {
        self.current_program.get()
    }

    pub(crate) fn uniform_check_program(
        &self,
        program: &WebGLProgram,
        location: &WebGLUniformLocation,
    ) -> WebGLResult<()> {
        self.validate_ownership(program)?;

        if program.is_deleted() ||
            !program.is_linked() ||
            self.context_id() != location.context_id() ||
            program.id() != location.program_id() ||
            program.link_generation() != location.link_generation()
        {
            return Err(InvalidOperation);
        }

        Ok(())
    }

    fn uniform_vec_section_int(
        &self,
        no_gc: &NoGC,
        vec: Int32ArrayOrLongSequence,
        offset: u32,
        length: u32,
        uniform_size: usize,
        uniform_location: &WebGLUniformLocation,
    ) -> WebGLResult<Vec<i32>> {
        let vec = match vec {
            Int32ArrayOrLongSequence::Int32Array(v) => {
                Cow::Borrowed(v.as_slice_safe(no_gc).unwrap_or(&[]))
            },
            Int32ArrayOrLongSequence::LongSequence(v) => Cow::Owned(v),
        };
        self.uniform_vec_section::<i32>(vec, offset, length, uniform_size, uniform_location)
    }

    fn uniform_vec_section_float(
        &self,
        no_gc: &NoGC,
        vec: Float32ArrayOrUnrestrictedFloatSequence,
        offset: u32,
        length: u32,
        uniform_size: usize,
        uniform_location: &WebGLUniformLocation,
    ) -> WebGLResult<Vec<f32>> {
        let vec = match vec {
            Float32ArrayOrUnrestrictedFloatSequence::Float32Array(v) => {
                Cow::Borrowed(v.as_slice_safe(no_gc).unwrap_or(&[]))
            },
            Float32ArrayOrUnrestrictedFloatSequence::UnrestrictedFloatSequence(v) => Cow::Owned(v),
        };
        self.uniform_vec_section::<f32>(vec, offset, length, uniform_size, uniform_location)
    }

    pub(crate) fn uniform_vec_section<T: Clone>(
        &self,
        vec: Cow<'_, [T]>,
        offset: u32,
        length: u32,
        uniform_size: usize,
        uniform_location: &WebGLUniformLocation,
    ) -> WebGLResult<Vec<T>> {
        let offset = offset as usize;
        if offset > vec.len() {
            return Err(InvalidValue);
        }

        let length = if length > 0 {
            length as usize
        } else {
            vec.len() - offset
        };
        if length > vec.len() - offset {
            return Err(InvalidValue);
        }

        if length < uniform_size || length % uniform_size != 0 {
            return Err(InvalidValue);
        }
        if uniform_location.size().is_none() && length != uniform_size {
            return Err(InvalidOperation);
        }

        Ok(if offset == 0 && length == vec.len() {
            vec.into_owned()
        } else {
            vec[offset..offset + length].to_vec()
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn uniform_matrix_section(
        &self,
        no_gc: &NoGC,
        vec: Float32ArrayOrUnrestrictedFloatSequence,
        offset: u32,
        length: u32,
        transpose: bool,
        uniform_size: usize,
        uniform_location: &WebGLUniformLocation,
    ) -> WebGLResult<Vec<f32>> {
        if transpose {
            return Err(InvalidValue);
        }
        self.uniform_vec_section_float(no_gc, vec, offset, length, uniform_size, uniform_location)
    }

    pub(crate) fn get_draw_framebuffer_slot(&self) -> &MutNullableDom<WebGLFramebuffer> {
        &self.bound_draw_framebuffer
    }

    pub(crate) fn get_read_framebuffer_slot(&self) -> &MutNullableDom<WebGLFramebuffer> {
        &self.bound_read_framebuffer
    }

    pub(crate) fn validate_new_framebuffer_binding(
        &self,
        framebuffer: Option<&WebGLFramebuffer>,
    ) -> WebGLResult<()> {
        if let Some(fb) = framebuffer {
            self.validate_ownership(fb)?;
            if fb.is_deleted() {
                // From the WebGL spec:
                //
                //     "An attempt to bind a deleted framebuffer will
                //      generate an INVALID_OPERATION error, and the
                //      current binding will remain untouched."
                return Err(InvalidOperation);
            }
        }
        Ok(())
    }

    pub(crate) fn bind_framebuffer_to(
        &self,
        target: u32,
        framebuffer: Option<&WebGLFramebuffer>,
        slot: &MutNullableDom<WebGLFramebuffer>,
    ) {
        match framebuffer {
            Some(framebuffer) => framebuffer.bind(target),
            None => {
                // Bind the default framebuffer
                let cmd =
                    WebGLCommand::BindFramebuffer(target, WebGLFramebufferBindingRequest::Default);
                self.send_command(cmd);
            },
        }
        slot.set(framebuffer);
    }

    pub(crate) fn renderbuffer_storage(
        &self,
        target: u32,
        samples: i32,
        internal_format: u32,
        width: i32,
        height: i32,
    ) {
        if target != constants::RENDERBUFFER {
            return self.webgl_error(InvalidEnum);
        }

        let max = self.limits.max_renderbuffer_size;

        if samples < 0 || width < 0 || width as u32 > max || height < 0 || height as u32 > max {
            return self.webgl_error(InvalidValue);
        }

        let Some(rb) = self.bound_renderbuffer.get() else {
            return self.webgl_error(InvalidOperation);
        };

        if let Err(error) = rb.storage(samples, internal_format, width, height) {
            self.webgl_error(error);
        }

        if let Some(fb) = self.bound_draw_framebuffer.get() {
            fb.invalidate_renderbuffer(&rb);
        }

        // FIXME: https://github.com/servo/servo/issues/13710
    }

    pub(crate) fn valid_color_attachment_enum(&self, attachment: u32) -> bool {
        let last_slot = constants::COLOR_ATTACHMENT0 + self.limits().max_color_attachments - 1;
        constants::COLOR_ATTACHMENT0 <= attachment && attachment <= last_slot
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compressed_tex_image_2d(
        &self,
        target: u32,
        level: i32,
        internal_format: u32,
        width: i32,
        height: i32,
        border: i32,
        data: &[u8],
    ) {
        let validator = CompressedTexImage2DValidator::new(
            self,
            target,
            level,
            width,
            height,
            border,
            internal_format,
            data.len(),
        );
        let CommonCompressedTexImage2DValidatorResult {
            texture,
            target,
            level,
            width,
            height,
            compression,
        } = match validator.validate() {
            Ok(result) => result,
            Err(_) => return,
        };

        if texture.is_immutable() {
            return self.webgl_error(InvalidOperation);
        }

        let size = Size2D::new(width, height);
        let data = GenericSharedMemory::from_bytes(data);

        if let Err(error) = texture.initialize(
            target,
            size.width,
            size.height,
            1,
            compression.format,
            level,
            Some(TexDataType::UnsignedByte),
        ) {
            self.webgl_error(error);
        }

        self.send_command(WebGLCommand::CompressedTexImage2D {
            target: target.as_gl_constant(),
            level,
            internal_format,
            size: Size2D::new(width, height),
            data: data.into(),
        });

        if let Some(fb) = self.bound_draw_framebuffer.get() {
            fb.invalidate_texture(&texture);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compressed_tex_sub_image_2d(
        &self,
        target: u32,
        level: i32,
        xoffset: i32,
        yoffset: i32,
        width: i32,
        height: i32,
        format: u32,
        data: &[u8],
    ) {
        let validator = CompressedTexSubImage2DValidator::new(
            self,
            target,
            level,
            xoffset,
            yoffset,
            width,
            height,
            format,
            data.len(),
        );
        let CommonCompressedTexImage2DValidatorResult {
            texture: _,
            target,
            level,
            width,
            height,
            ..
        } = match validator.validate() {
            Ok(result) => result,
            Err(_) => return,
        };

        let data = GenericSharedMemory::from_bytes(data);

        self.send_command(WebGLCommand::CompressedTexSubImage2D {
            target: target.as_gl_constant(),
            level: level as i32,
            xoffset,
            yoffset,
            size: Size2D::new(width, height),
            format,
            data: data.into(),
        });
    }

    pub(crate) fn uniform1iv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Int32ArrayOrLongSequence,
        src_offset: u32,
        src_length: u32,
    ) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL |
                constants::INT |
                constants::SAMPLER_2D |
                WebGL2RenderingContextConstants::SAMPLER_2D_ARRAY |
                WebGL2RenderingContextConstants::SAMPLER_3D |
                constants::SAMPLER_CUBE => {},
                _ => return Err(InvalidOperation),
            }

            let val =
                self.uniform_vec_section_int(no_gc, val, src_offset, src_length, 1, location)?;

            match location.type_() {
                constants::SAMPLER_2D |
                constants::SAMPLER_CUBE |
                WebGL2RenderingContextConstants::SAMPLER_2D_ARRAY |
                WebGL2RenderingContextConstants::SAMPLER_3D => {
                    for &v in val
                        .iter()
                        .take(cmp::min(location.size().unwrap_or(1) as usize, val.len()))
                    {
                        if v < 0 || v as u32 >= self.limits.max_combined_texture_image_units {
                            return Err(InvalidValue);
                        }
                    }
                },
                _ => {},
            }
            self.send_command(WebGLCommand::Uniform1iv(location.id(), val));
            Ok(())
        });
    }

    pub(crate) fn uniform1fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Float32ArrayOrUnrestrictedFloatSequence,
        src_offset: u32,
        src_length: u32,
    ) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL | constants::FLOAT => {},
                _ => return Err(InvalidOperation),
            }
            let val =
                self.uniform_vec_section_float(no_gc, val, src_offset, src_length, 1, location)?;
            self.send_command(WebGLCommand::Uniform1fv(location.id(), val));
            Ok(())
        });
    }

    pub(crate) fn uniform2fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Float32ArrayOrUnrestrictedFloatSequence,
        src_offset: u32,
        src_length: u32,
    ) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL_VEC2 | constants::FLOAT_VEC2 => {},
                _ => return Err(InvalidOperation),
            }
            let val =
                self.uniform_vec_section_float(no_gc, val, src_offset, src_length, 2, location)?;
            self.send_command(WebGLCommand::Uniform2fv(location.id(), val));
            Ok(())
        });
    }

    pub(crate) fn uniform2iv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Int32ArrayOrLongSequence,
        src_offset: u32,
        src_length: u32,
    ) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL_VEC2 | constants::INT_VEC2 => {},
                _ => return Err(InvalidOperation),
            }
            let val =
                self.uniform_vec_section_int(no_gc, val, src_offset, src_length, 2, location)?;
            self.send_command(WebGLCommand::Uniform2iv(location.id(), val));
            Ok(())
        });
    }

    pub(crate) fn uniform3fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Float32ArrayOrUnrestrictedFloatSequence,
        src_offset: u32,
        src_length: u32,
    ) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL_VEC3 | constants::FLOAT_VEC3 => {},
                _ => return Err(InvalidOperation),
            }
            let val =
                self.uniform_vec_section_float(no_gc, val, src_offset, src_length, 3, location)?;
            self.send_command(WebGLCommand::Uniform3fv(location.id(), val));
            Ok(())
        });
    }

    pub(crate) fn uniform3iv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Int32ArrayOrLongSequence,
        src_offset: u32,
        src_length: u32,
    ) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL_VEC3 | constants::INT_VEC3 => {},
                _ => return Err(InvalidOperation),
            }
            let val =
                self.uniform_vec_section_int(no_gc, val, src_offset, src_length, 3, location)?;
            self.send_command(WebGLCommand::Uniform3iv(location.id(), val));
            Ok(())
        });
    }

    pub(crate) fn uniform4iv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Int32ArrayOrLongSequence,
        src_offset: u32,
        src_length: u32,
    ) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL_VEC4 | constants::INT_VEC4 => {},
                _ => return Err(InvalidOperation),
            }
            let val =
                self.uniform_vec_section_int(no_gc, val, src_offset, src_length, 4, location)?;
            self.send_command(WebGLCommand::Uniform4iv(location.id(), val));
            Ok(())
        });
    }

    pub(crate) fn uniform4fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Float32ArrayOrUnrestrictedFloatSequence,
        src_offset: u32,
        src_length: u32,
    ) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL_VEC4 | constants::FLOAT_VEC4 => {},
                _ => return Err(InvalidOperation),
            }
            let val =
                self.uniform_vec_section_float(no_gc, val, src_offset, src_length, 4, location)?;
            self.send_command(WebGLCommand::Uniform4fv(location.id(), val));
            Ok(())
        });
    }

    pub(crate) fn uniform_matrix_2fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        transpose: bool,
        val: Float32ArrayOrUnrestrictedFloatSequence,
        src_offset: u32,
        src_length: u32,
    ) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::FLOAT_MAT2 => {},
                _ => return Err(InvalidOperation),
            }
            let val = self.uniform_matrix_section(
                no_gc, val, src_offset, src_length, transpose, 4, location,
            )?;
            self.send_command(WebGLCommand::UniformMatrix2fv(location.id(), val));
            Ok(())
        });
    }

    pub(crate) fn uniform_matrix_3fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        transpose: bool,
        val: Float32ArrayOrUnrestrictedFloatSequence,
        src_offset: u32,
        src_length: u32,
    ) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::FLOAT_MAT3 => {},
                _ => return Err(InvalidOperation),
            }
            let val = self.uniform_matrix_section(
                no_gc, val, src_offset, src_length, transpose, 9, location,
            )?;
            self.send_command(WebGLCommand::UniformMatrix3fv(location.id(), val));
            Ok(())
        });
    }

    pub(crate) fn uniform_matrix_4fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        transpose: bool,
        val: Float32ArrayOrUnrestrictedFloatSequence,
        src_offset: u32,
        src_length: u32,
    ) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::FLOAT_MAT4 => {},
                _ => return Err(InvalidOperation),
            }
            let val = self.uniform_matrix_section(
                no_gc, val, src_offset, src_length, transpose, 16, location,
            )?;
            self.send_command(WebGLCommand::UniformMatrix4fv(location.id(), val));
            Ok(())
        });
    }

    pub(crate) fn get_buffer_param(
        &self,
        buffer: Option<DomRoot<WebGLBuffer>>,
        parameter: u32,
        mut retval: MutableHandleValue,
    ) {
        let Some(buffer) = buffer else {
            self.webgl_error(InvalidOperation);
            return retval.set(NullValue());
        };

        retval.set(match parameter {
            constants::BUFFER_SIZE => Int32Value(buffer.capacity() as i32),
            constants::BUFFER_USAGE => Int32Value(buffer.usage() as i32),
            _ => {
                self.webgl_error(InvalidEnum);
                NullValue()
            },
        })
    }
}

impl CanvasContext for WebGLRenderingContext {
    type ID = WebGLContextId;

    fn context_id(&self) -> Self::ID {
        self.droppable.webgl_sender.context_id()
    }

    fn canvas(&self) -> Option<RootedHTMLCanvasElementOrOffscreenCanvas> {
        Some(RootedHTMLCanvasElementOrOffscreenCanvas::from(&self.canvas))
    }

    fn resize(&self) {
        let size = self.size().cast();

        let (sender, receiver) = webgl_channel().unwrap();
        let (size_sender, size_receiver) = generic_channel::channel().unwrap();
        self.droppable
            .webgl_sender
            .send_resize(size, sender, size_sender)
            .unwrap();

        let size = size_receiver
            .recv()
            .expect("Could not receive size from webgl thread");
        let area = size.cast::<usize>().area();

        self.size.set(size);

        self.reflector_.update_memory_size(self, area * 4);

        if let Err(msg) = receiver.recv().unwrap() {
            error!("Error resizing WebGLContext: {}", msg);
            return;
        };

        // ClearColor needs to be restored because after a resize the GLContext is recreated
        // and the framebuffer is cleared using the default black transparent color.
        let color = self.current_clear_color.get();
        self.send_command(WebGLCommand::ClearColor(color.0, color.1, color.2, color.3));

        // WebGL Spec: Scissor rect must not change if the canvas is resized.
        // See: webgl/conformance-1.0.3/conformance/rendering/gl-scissor-canvas-dimensions.html
        // NativeContext handling library changes the scissor after a resize, so we need to reset the
        // default scissor when the canvas was created or the last scissor that the user set.
        let rect = self.current_scissor.get();
        self.send_command(WebGLCommand::Scissor(rect.0, rect.1, rect.2, rect.3));

        // Bound texture must not change when the canvas is resized.
        // Right now surfman generates a new FBO and the bound texture is changed
        // in order to create a new render to texture attachment.
        // Send a command to re-bind the TEXTURE_2D, if any.
        if let Some(texture) = self
            .textures
            .active_texture_slot(constants::TEXTURE_2D, self.webgl_version())
            .unwrap()
            .get()
        {
            self.send_command(WebGLCommand::BindTexture(
                constants::TEXTURE_2D,
                Some(texture.id()),
            ));
        }

        // Bound framebuffer must not change when the canvas is resized.
        // Right now surfman generates a new FBO on resize.
        // Send a command to re-bind the framebuffer, if any.
        if let Some(fbo) = self.bound_draw_framebuffer.get() {
            let id = WebGLFramebufferBindingRequest::Explicit(fbo.id());
            self.send_command(WebGLCommand::BindFramebuffer(constants::FRAMEBUFFER, id));
        }
    }

    fn reset_bitmap(&self) {
        warn!("The WebGLRenderingContext 'reset_bitmap' is not implemented yet");
    }

    // Used by HTMLCanvasElement.toDataURL
    //
    // This emits errors quite liberally, but the spec says that this operation
    // can fail and that it is UB what happens in that case.
    //
    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#2.2>
    fn get_image_data(&self) -> Option<Snapshot> {
        if let Err(error) = self.validate_read_framebuffer() {
            self.webgl_error(error);
            return None;
        }

        let mut size = self.size().cast();

        let Some((fb_width, fb_height)) = self.get_current_framebuffer_size() else {
            self.webgl_error(InvalidOperation);
            return None;
        };

        size.width = cmp::min(size.width, fb_width as u32);
        size.height = cmp::min(size.height, fb_height as u32);

        let (sender, receiver) = generic_channel::channel().unwrap();
        self.send_command(WebGLCommand::ReadPixels(
            Rect::from_size(size),
            constants::RGBA,
            constants::UNSIGNED_BYTE,
            sender,
        ));
        let (gl_data, alpha_mode) = receiver.recv().unwrap();
        // GL pixel rows are bottom-up, needs y-flip before making snapshot
        let mut data = gl_data.to_vec();
        pixels::flip_y_rgba8_image_inplace(size, &mut data);
        Some(Snapshot::from_vec(
            size.cast(),
            SnapshotPixelFormat::RGBA,
            alpha_mode,
            data,
        ))
    }

    fn mark_as_dirty(&self) {
        // If we have a bound framebuffer, then don't mark the canvas as dirty.
        if self.bound_draw_framebuffer.get().is_some() {
            return;
        }

        // Dirtying the canvas is unnecessary if we're actively displaying immersive
        // XR content right now. Offscreen contexts/workers have no window.
        if self
            .global()
            .downcast::<Window>()
            .is_some_and(|window| window.in_immersive_xr_session())
        {
            return;
        }

        self.canvas.mark_as_dirty();
    }
}

#[cfg(not(feature = "webgl_backtrace"))]
#[inline]
pub(crate) fn capture_webgl_backtrace() -> WebGLCommandBacktrace {
    WebGLCommandBacktrace {}
}

#[cfg(feature = "webgl_backtrace")]
#[cfg_attr(feature = "webgl_backtrace", expect(unsafe_code))]
pub(crate) fn capture_webgl_backtrace() -> WebGLCommandBacktrace {
    let bt = Backtrace::new();
    unsafe {
        // TODO: https://github.com/servo/servo/issues/40600
        #[expect(unsafe_code)]
        let mut cx = unsafe { script_bindings::script_runtime::temp_cx() };
        capture_stack!(&in(cx) let stack);
        WebGLCommandBacktrace {
            backtrace: format!("{:?}", bt),
            js_backtrace: stack.and_then(|s| s.as_string(None, js::jsapi::StackFormat::Default)),
        }
    }
}

impl WebGLRenderingContextMethods<crate::DomTypeHolder> for WebGLRenderingContext {
    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.1>
    fn Canvas(&self) -> RootedHTMLCanvasElementOrOffscreenCanvas {
        RootedHTMLCanvasElementOrOffscreenCanvas::from(&self.canvas)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.11>
    fn Flush(&self) {
        self.send_command(WebGLCommand::Flush);
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.11>
    fn Finish(&self) {
        let (sender, receiver) = webgl_channel().unwrap();
        self.send_command(WebGLCommand::Finish(sender));
        receiver.recv().unwrap()
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.1>
    fn DrawingBufferWidth(&self) -> i32 {
        let (sender, receiver) = webgl_channel().unwrap();
        self.send_command(WebGLCommand::DrawingBufferWidth(sender));
        receiver.recv().unwrap()
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.1>
    fn DrawingBufferHeight(&self) -> i32 {
        let (sender, receiver) = webgl_channel().unwrap();
        self.send_command(WebGLCommand::DrawingBufferHeight(sender));
        receiver.recv().unwrap()
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.5>
    fn GetBufferParameter(
        &self,
        cx: &mut JSContext,
        target: u32,
        parameter: u32,
        mut retval: MutableHandleValue,
    ) {
        let buffer = match self.bound_buffer(cx, target) {
            Ok(buffer) => buffer,
            Err(error) => {
                self.webgl_error(error);
                return retval.set(NullValue());
            },
        };
        self.get_buffer_param(buffer, parameter, retval)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn GetParameter(&self, cx: &mut JSContext, parameter: u32, mut retval: MutableHandleValue) {
        if !self
            .extension_manager
            .is_get_parameter_name_enabled(parameter)
        {
            self.webgl_error(WebGLError::InvalidEnum);
            return retval.set(NullValue());
        }

        match parameter {
            constants::ARRAY_BUFFER_BINDING => {
                self.bound_buffer_array.get().to_jsval(cx, retval);
                return;
            },
            constants::CURRENT_PROGRAM => {
                self.current_program.get().to_jsval(cx, retval);
                return;
            },
            constants::ELEMENT_ARRAY_BUFFER_BINDING => {
                let buffer = self.current_vao(cx).element_array_buffer().get();
                buffer.to_jsval(cx, retval);
                return;
            },
            constants::FRAMEBUFFER_BINDING => {
                self.bound_draw_framebuffer.get().to_jsval(cx, retval);
                return;
            },
            constants::RENDERBUFFER_BINDING => {
                self.bound_renderbuffer.get().to_jsval(cx, retval);
                return;
            },
            constants::TEXTURE_BINDING_2D |
            WebGL2RenderingContextConstants::TEXTURE_BINDING_2D_ARRAY |
            WebGL2RenderingContextConstants::TEXTURE_BINDING_3D |
            constants::TEXTURE_BINDING_CUBE_MAP => {
                let target = match parameter {
                    constants::TEXTURE_BINDING_2D => constants::TEXTURE_2D,
                    WebGL2RenderingContextConstants::TEXTURE_BINDING_2D_ARRAY => {
                        WebGL2RenderingContextConstants::TEXTURE_2D_ARRAY
                    },
                    WebGL2RenderingContextConstants::TEXTURE_BINDING_3D => {
                        WebGL2RenderingContextConstants::TEXTURE_3D
                    },
                    constants::TEXTURE_BINDING_CUBE_MAP => constants::TEXTURE_CUBE_MAP,
                    _ => unreachable!(),
                };
                let slot = match self
                    .textures
                    .active_texture_slot(target, self.webgl_version())
                {
                    Ok(slot) => slot,
                    Err(err) => {
                        self.webgl_error(err);
                        return retval.set(NullValue());
                    },
                };
                let texture = slot.get();
                texture.to_jsval(cx, retval);
                return;
            },
            OESVertexArrayObjectConstants::VERTEX_ARRAY_BINDING_OES => {
                let vao = self.current_vao.get().filter(|vao| vao.id().is_some());
                vao.to_jsval(cx, retval);
                return;
            },
            // In readPixels we currently support RGBA/UBYTE only.  If
            // we wanted to support other formats, we could ask the
            // driver, but we would need to check for
            // GL_OES_read_format support (assuming an underlying GLES
            // driver. Desktop is happy to format convert for us).
            constants::IMPLEMENTATION_COLOR_READ_FORMAT => {
                if self.validate_read_framebuffer().is_err() {
                    self.webgl_error(InvalidOperation);
                    return retval.set(NullValue());
                }
                return retval.set(Int32Value(constants::RGBA as i32));
            },
            constants::IMPLEMENTATION_COLOR_READ_TYPE => {
                if self.validate_read_framebuffer().is_err() {
                    self.webgl_error(InvalidOperation);
                    return retval.set(NullValue());
                }
                return retval.set(Int32Value(constants::UNSIGNED_BYTE as i32));
            },
            constants::COMPRESSED_TEXTURE_FORMATS => {
                let format_ids = self.extension_manager.get_tex_compression_ids();

                rooted!(&in(cx) let mut rval = ptr::null_mut::<JSObject>());
                create_buffer_source::<Uint32>(cx, &format_ids, rval.handle_mut()).unwrap();
                return retval.set(ObjectValue(rval.get()));
            },
            constants::VERSION => {
                "WebGL 1.0".to_jsval(cx, retval);
                return;
            },
            constants::RENDERER | constants::VENDOR => {
                "Mozilla/Servo".to_jsval(cx, retval);
                return;
            },
            WEBGLDebugRendererInfoConstants::UNMASKED_VENDOR_WEBGL |
            WEBGLDebugRendererInfoConstants::UNMASKED_RENDERER_WEBGL => {
                let param = if parameter == WEBGLDebugRendererInfoConstants::UNMASKED_VENDOR_WEBGL {
                    ParameterString::UnmaskedVendor
                } else {
                    ParameterString::UnmaskedRenderer
                };
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetParameterString(param, sender));
                receiver.recv().unwrap().to_jsval(cx, retval);
                return;
            },
            constants::SHADING_LANGUAGE_VERSION => {
                "WebGL GLSL ES 1.0".to_jsval(cx, retval);
                return;
            },
            constants::UNPACK_FLIP_Y_WEBGL => {
                let unpack = self.texture_unpacking_settings.get();
                retval.set(BooleanValue(unpack.contains(TextureUnpacking::FLIP_Y_AXIS)));
                return;
            },
            constants::UNPACK_PREMULTIPLY_ALPHA_WEBGL => {
                let unpack = self.texture_unpacking_settings.get();
                retval.set(BooleanValue(
                    unpack.contains(TextureUnpacking::PREMULTIPLY_ALPHA),
                ));
                return;
            },
            constants::PACK_ALIGNMENT => {
                retval.set(UInt32Value(self.texture_packing_alignment.get() as u32));
                return;
            },
            constants::UNPACK_ALIGNMENT => {
                retval.set(UInt32Value(self.texture_unpacking_alignment.get()));
                return;
            },
            constants::UNPACK_COLORSPACE_CONVERSION_WEBGL => {
                let unpack = self.texture_unpacking_settings.get();
                retval.set(UInt32Value(
                    if unpack.contains(TextureUnpacking::CONVERT_COLORSPACE) {
                        constants::BROWSER_DEFAULT_WEBGL
                    } else {
                        constants::NONE
                    },
                ));
                return;
            },
            _ => {},
        }

        // Handle any MAX_ parameters by retrieving the limits that were stored
        // when this context was created.
        let limit = match parameter {
            constants::MAX_VERTEX_ATTRIBS => Some(self.limits.max_vertex_attribs),
            constants::MAX_TEXTURE_SIZE => Some(self.limits.max_tex_size),
            constants::MAX_CUBE_MAP_TEXTURE_SIZE => Some(self.limits.max_cube_map_tex_size),
            constants::MAX_COMBINED_TEXTURE_IMAGE_UNITS => {
                Some(self.limits.max_combined_texture_image_units)
            },
            constants::MAX_FRAGMENT_UNIFORM_VECTORS => {
                Some(self.limits.max_fragment_uniform_vectors)
            },
            constants::MAX_RENDERBUFFER_SIZE => Some(self.limits.max_renderbuffer_size),
            constants::MAX_TEXTURE_IMAGE_UNITS => Some(self.limits.max_texture_image_units),
            constants::MAX_VARYING_VECTORS => Some(self.limits.max_varying_vectors),
            constants::MAX_VERTEX_TEXTURE_IMAGE_UNITS => {
                Some(self.limits.max_vertex_texture_image_units)
            },
            constants::MAX_VERTEX_UNIFORM_VECTORS => Some(self.limits.max_vertex_uniform_vectors),
            _ => None,
        };
        if let Some(limit) = limit {
            retval.set(UInt32Value(limit));
            return;
        }

        if let Ok(value) = self.capabilities.is_enabled(parameter) {
            retval.set(BooleanValue(value));
            return;
        }

        let param = match Parameter::from_u32(parameter) {
            Ok(param) => param,
            Err(error) => {
                self.webgl_error(error);
                return retval.set(NullValue());
            },
        };

        match param {
            Parameter::Bool(param) => {
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetParameterBool(param, sender));
                retval.set(BooleanValue(receiver.recv().unwrap()))
            },
            Parameter::Bool4(param) => {
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetParameterBool4(param, sender));
                receiver.recv().unwrap().to_jsval(cx, retval);
            },
            Parameter::Int(param) => {
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetParameterInt(param, sender));
                retval.set(Int32Value(receiver.recv().unwrap()))
            },
            Parameter::UInt(param) => {
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetParameterUInt(param, sender));
                retval.set(UInt32Value(receiver.recv().unwrap()))
            },
            Parameter::Int2(param) => {
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetParameterInt2(param, sender));
                rooted!(&in(cx) let mut rval = ptr::null_mut::<JSObject>());
                create_buffer_source::<Int32>(cx, &receiver.recv().unwrap(), rval.handle_mut())
                    .unwrap();
                retval.set(ObjectValue(rval.get()))
            },
            Parameter::Int4(param) => {
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetParameterInt4(param, sender));
                rooted!(&in(cx) let mut rval = ptr::null_mut::<JSObject>());
                create_buffer_source::<Int32>(cx, &receiver.recv().unwrap(), rval.handle_mut())
                    .unwrap();
                retval.set(ObjectValue(rval.get()))
            },
            Parameter::Float(param) => {
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetParameterFloat(param, sender));
                retval.set(DoubleValue(receiver.recv().unwrap() as f64))
            },
            Parameter::Float2(param) => {
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetParameterFloat2(param, sender));
                rooted!(&in(cx) let mut rval = ptr::null_mut::<JSObject>());
                create_buffer_source::<Float32>(cx, &receiver.recv().unwrap(), rval.handle_mut())
                    .unwrap();
                retval.set(ObjectValue(rval.get()))
            },
            Parameter::Float4(param) => {
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetParameterFloat4(param, sender));
                rooted!(&in(cx) let mut rval = ptr::null_mut::<JSObject>());
                create_buffer_source::<Float32>(cx, &receiver.recv().unwrap(), rval.handle_mut())
                    .unwrap();
                retval.set(ObjectValue(rval.get()))
            },
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8>
    fn GetTexParameter(
        &self,
        _cx: &mut JSContext,
        target: u32,
        pname: u32,
        mut retval: MutableHandleValue,
    ) {
        let texture_slot = match self
            .textures
            .active_texture_slot(target, self.webgl_version())
        {
            Ok(texture_slot) => texture_slot,
            Err(error) => {
                self.webgl_error(error);
                return retval.set(NullValue());
            },
        };
        let Some(texture) = texture_slot.get() else {
            self.webgl_error(InvalidOperation);
            return retval.set(NullValue());
        };

        if !self
            .extension_manager
            .is_get_tex_parameter_name_enabled(pname)
        {
            self.webgl_error(InvalidEnum);
            return retval.set(NullValue());
        }

        match pname {
            constants::TEXTURE_MAG_FILTER => return retval.set(UInt32Value(texture.mag_filter())),
            constants::TEXTURE_MIN_FILTER => return retval.set(UInt32Value(texture.min_filter())),
            _ => {},
        }

        let texparam = match TexParameter::from_u32(pname) {
            Ok(texparam) => texparam,
            Err(error) => {
                self.webgl_error(error);
                return retval.set(NullValue());
            },
        };
        if self.webgl_version() < texparam.required_webgl_version() {
            self.webgl_error(InvalidEnum);
            return retval.set(NullValue());
        }

        if let Some(value) = texture.maybe_get_tex_parameter(texparam) {
            match value {
                TexParameterValue::Float(v) => retval.set(DoubleValue(v as f64)),
                TexParameterValue::Int(v) => retval.set(Int32Value(v)),
                TexParameterValue::Bool(v) => retval.set(BooleanValue(v)),
            }
            return;
        }

        match texparam {
            TexParameter::Float(param) => {
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetTexParameterFloat(target, param, sender));
                retval.set(DoubleValue(receiver.recv().unwrap() as f64))
            },
            TexParameter::Int(param) => {
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetTexParameterInt(target, param, sender));
                retval.set(Int32Value(receiver.recv().unwrap()))
            },
            TexParameter::Bool(param) => {
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetTexParameterBool(target, param, sender));
                retval.set(BooleanValue(receiver.recv().unwrap()))
            },
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn GetError(&self) -> u32 {
        let error_code = if let Some(error) = self.last_error.get() {
            match error {
                WebGLError::InvalidEnum => constants::INVALID_ENUM,
                WebGLError::InvalidFramebufferOperation => constants::INVALID_FRAMEBUFFER_OPERATION,
                WebGLError::InvalidValue => constants::INVALID_VALUE,
                WebGLError::InvalidOperation => constants::INVALID_OPERATION,
                WebGLError::OutOfMemory => constants::OUT_OF_MEMORY,
                WebGLError::ContextLost => constants::CONTEXT_LOST_WEBGL,
            }
        } else {
            constants::NO_ERROR
        };
        self.last_error.set(None);
        error_code
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.2>
    fn GetContextAttributes(&self) -> Option<WebGLContextAttributes> {
        let (sender, receiver) = webgl_channel().unwrap();

        // If the send does not succeed, assume context lost
        let backtrace = capture_webgl_backtrace();
        if self
            .droppable
            .webgl_sender
            .send(WebGLCommand::GetContextAttributes(sender), backtrace)
            .is_err()
        {
            return None;
        }

        let attrs = receiver.recv().unwrap();

        Some(WebGLContextAttributes {
            alpha: attrs.alpha,
            antialias: attrs.antialias,
            depth: attrs.depth,
            failIfMajorPerformanceCaveat: false,
            preferLowPowerToHighPerformance: false,
            premultipliedAlpha: attrs.premultiplied_alpha,
            preserveDrawingBuffer: attrs.preserve_drawing_buffer,
            stencil: attrs.stencil,
        })
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.13>
    fn IsContextLost(&self) -> bool {
        false
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.14>
    fn GetSupportedExtensions(&self) -> Option<Vec<DOMString>> {
        self.extension_manager
            .init_once(|| self.get_gl_extensions());
        let extensions = self.extension_manager.get_supported_extensions();
        Some(
            extensions
                .iter()
                .map(|name| DOMString::from(*name))
                .collect(),
        )
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.14>
    fn GetExtension(
        &self,
        cx: &mut js::context::JSContext,
        name: DOMString,
        rval: MutableHandleObject,
    ) {
        self.extension_manager
            .init_once(|| self.get_gl_extensions());
        self.extension_manager
            .get_or_init_extension(cx, &name, self, rval);
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn ActiveTexture(&self, texture: u32) {
        if let Err(error) = self.textures.set_active_unit_enum(texture) {
            return self.webgl_error(error);
        }
        self.send_command(WebGLCommand::ActiveTexture(texture));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn BlendColor(&self, r: f32, g: f32, b: f32, a: f32) {
        self.send_command(WebGLCommand::BlendColor(r, g, b, a));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn BlendEquation(&self, mode: u32) {
        if let Err(error) = self.validate_blend_mode(mode) {
            return self.webgl_error(error);
        }
        self.send_command(WebGLCommand::BlendEquation(mode))
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn BlendEquationSeparate(&self, mode_rgb: u32, mode_alpha: u32) {
        if let Err(error) = self.validate_blend_mode(mode_rgb) {
            return self.webgl_error(error);
        }
        if let Err(error) = self.validate_blend_mode(mode_alpha) {
            return self.webgl_error(error);
        }
        self.send_command(WebGLCommand::BlendEquationSeparate(mode_rgb, mode_alpha));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn BlendFunc(&self, src_factor: u32, dest_factor: u32) {
        // From the WebGL 1.0 spec, 6.13: Viewport Depth Range:
        //
        //     A call to blendFunc will generate an INVALID_OPERATION error if one of the two
        //     factors is set to CONSTANT_COLOR or ONE_MINUS_CONSTANT_COLOR and the other to
        //     CONSTANT_ALPHA or ONE_MINUS_CONSTANT_ALPHA.
        if has_invalid_blend_constants(src_factor, dest_factor) {
            return self.webgl_error(InvalidOperation);
        }
        if has_invalid_blend_constants(dest_factor, src_factor) {
            return self.webgl_error(InvalidOperation);
        }

        self.send_command(WebGLCommand::BlendFunc(src_factor, dest_factor));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn BlendFuncSeparate(&self, src_rgb: u32, dest_rgb: u32, src_alpha: u32, dest_alpha: u32) {
        // From the WebGL 1.0 spec, 6.13: Viewport Depth Range:
        //
        //     A call to blendFuncSeparate will generate an INVALID_OPERATION error if srcRGB is
        //     set to CONSTANT_COLOR or ONE_MINUS_CONSTANT_COLOR and dstRGB is set to
        //     CONSTANT_ALPHA or ONE_MINUS_CONSTANT_ALPHA or vice versa.
        if has_invalid_blend_constants(src_rgb, dest_rgb) {
            return self.webgl_error(InvalidOperation);
        }
        if has_invalid_blend_constants(dest_rgb, src_rgb) {
            return self.webgl_error(InvalidOperation);
        }

        self.send_command(WebGLCommand::BlendFuncSeparate(
            src_rgb, dest_rgb, src_alpha, dest_alpha,
        ));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn AttachShader(&self, program: &WebGLProgram, shader: &WebGLShader) {
        if let Err(error) = self.validate_ownership(program) {
            return self.webgl_error(error);
        }
        if let Err(error) = self.validate_ownership(shader) {
            return self.webgl_error(error);
        }
        if let Err(error) = program.attach_shader(shader) {
            self.webgl_error(error);
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn DetachShader(&self, program: &WebGLProgram, shader: &WebGLShader) {
        if let Err(error) = self.validate_ownership(program) {
            return self.webgl_error(error);
        }
        if let Err(error) = self.validate_ownership(shader) {
            return self.webgl_error(error);
        }
        if let Err(error) = program.detach_shader(shader) {
            self.webgl_error(error);
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn BindAttribLocation(&self, program: &WebGLProgram, index: u32, name: DOMString) {
        if let Err(error) = self.validate_ownership(program) {
            return self.webgl_error(error);
        }
        if let Err(error) = program.bind_attrib_location(index, name) {
            self.webgl_error(error);
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.5>
    fn BindBuffer(&self, cx: &mut JSContext, target: u32, buffer: Option<&WebGLBuffer>) {
        let slot = match target {
            constants::ARRAY_BUFFER => &self.bound_buffer_array,
            constants::ELEMENT_ARRAY_BUFFER => {
                return self.current_vao(cx).bind_element_array_buffer(self, buffer);
            },
            _ => return self.webgl_error(InvalidEnum),
        };
        self.bind_buffer_maybe(slot, target, buffer);
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.6>
    fn BindFramebuffer(&self, target: u32, framebuffer: Option<&WebGLFramebuffer>) {
        if let Err(error) = self.validate_new_framebuffer_binding(framebuffer) {
            return self.webgl_error(error);
        }

        if target != constants::FRAMEBUFFER {
            return self.webgl_error(InvalidEnum);
        }

        self.bind_framebuffer_to(target, framebuffer, &self.bound_draw_framebuffer)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.7>
    fn BindRenderbuffer(&self, target: u32, renderbuffer: Option<&WebGLRenderbuffer>) {
        if let Some(rb) = renderbuffer &&
            let Err(error) = self.validate_ownership(rb)
        {
            return self.webgl_error(error);
        }

        if target != constants::RENDERBUFFER {
            return self.webgl_error(InvalidEnum);
        }

        match renderbuffer {
            // Implementations differ on what to do in the deleted
            // case: Chromium currently unbinds, and Gecko silently
            // returns.  The conformance tests don't cover this case.
            Some(renderbuffer) if !renderbuffer.is_deleted() => {
                self.bound_renderbuffer.set(Some(renderbuffer));
                renderbuffer.bind(target);
            },
            _ => {
                if renderbuffer.is_some() {
                    self.webgl_error(InvalidOperation);
                }

                self.bound_renderbuffer.set(None);
                // Unbind the currently bound renderbuffer
                self.send_command(WebGLCommand::BindRenderbuffer(target, None));
            },
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8>
    fn BindTexture(&self, target: u32, texture: Option<&WebGLTexture>) {
        if let Some(texture) = texture &&
            let Err(error) = self.validate_ownership(texture)
        {
            return self.webgl_error(error);
        }

        let texture_slot = match self
            .textures
            .active_texture_slot(target, self.webgl_version())
        {
            Ok(texture_slot) => texture_slot,
            Err(error) => return self.webgl_error(error),
        };

        if let Some(texture) = texture {
            if let Err(error) = texture.bind(target) {
                return self.webgl_error(error);
            }
        } else {
            self.send_command(WebGLCommand::BindTexture(target, None));
        }
        texture_slot.set(texture);
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8>
    fn GenerateMipmap(&self, target: u32) {
        let texture_slot = match self
            .textures
            .active_texture_slot(target, self.webgl_version())
        {
            Ok(texture_slot) => texture_slot,
            Err(error) => return self.webgl_error(error),
        };
        let Some(texture) = texture_slot.get() else {
            return self.webgl_error(InvalidOperation);
        };
        if let Err(error) = texture.generate_mipmap() {
            self.webgl_error(error);
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.5>
    fn BufferData_(
        &self,
        cx: &mut JSContext,
        target: u32,
        data: Option<ArrayBufferViewOrArrayBuffer>,
        usage: u32,
    ) {
        let usage = match self.buffer_usage(usage) {
            Ok(usage) => usage,
            Err(error) => return self.webgl_error(error),
        };
        let bound_buffer = match self.bound_buffer(cx, target) {
            Ok(bound_buffer) => bound_buffer,
            Err(error) => return self.webgl_error(error),
        };
        self.buffer_data(cx.no_gc(), target, data, usage, bound_buffer)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.5>
    fn BufferData(&self, cx: &mut JSContext, target: u32, size: i64, usage: u32) {
        let usage = match self.buffer_usage(usage) {
            Ok(usage) => usage,
            Err(error) => return self.webgl_error(error),
        };
        let bound_buffer = match self.bound_buffer(cx, target) {
            Ok(bound_buffer) => bound_buffer,
            Err(error) => return self.webgl_error(error),
        };
        self.buffer_data_(target, size, usage, bound_buffer)
    }

    // https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.5
    fn BufferSubData(
        &self,
        cx: &mut JSContext,
        target: u32,
        offset: i64,
        data: ArrayBufferViewOrArrayBuffer,
    ) {
        let bound_buffer = match self.bound_buffer(cx, target) {
            Ok(bound_buffer) => bound_buffer,
            Err(error) => return self.webgl_error(error),
        };
        self.buffer_sub_data(cx.no_gc(), target, offset, data, bound_buffer)
    }

    // https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8
    fn CompressedTexImage2D(
        &self,
        no_gc: &NoGC,
        target: u32,
        level: i32,
        internal_format: u32,
        width: i32,
        height: i32,
        border: i32,
        data: CustomAutoRooterGuard<ArrayBufferView>,
    ) {
        let data = data.as_slice_safe(no_gc).unwrap_or(&[]);
        self.compressed_tex_image_2d(target, level, internal_format, width, height, border, data)
    }

    // https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8
    fn CompressedTexSubImage2D(
        &self,
        no_gc: &NoGC,
        target: u32,
        level: i32,
        xoffset: i32,
        yoffset: i32,
        width: i32,
        height: i32,
        format: u32,
        data: CustomAutoRooterGuard<ArrayBufferView>,
    ) {
        let data = data.as_slice_safe(no_gc).unwrap_or(&[]);
        self.compressed_tex_sub_image_2d(
            target, level, xoffset, yoffset, width, height, format, data,
        )
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8>
    fn CopyTexImage2D(
        &self,
        target: u32,
        level: i32,
        internal_format: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        border: i32,
    ) {
        if let Err(error) = self.validate_read_framebuffer() {
            return self.webgl_error(error);
        }

        let validator = CommonTexImage2DValidator::new(
            self,
            target,
            level,
            internal_format,
            width,
            height,
            border,
        );
        let CommonTexImage2DValidatorResult {
            texture,
            target,
            level,
            internal_format,
            width,
            height,
            border,
        } = match validator.validate() {
            Ok(result) => result,
            Err(_) => return,
        };

        if texture.is_immutable() {
            return self.webgl_error(InvalidOperation);
        }

        let source_format = match self.bound_draw_framebuffer.get() {
            Some(fb) => fb.attachment_effective_format(fb.read_buffer()),
            None => {
                let attrs = self.GetContextAttributes().unwrap();
                Some(if attrs.alpha {
                    TexFormat::RGBA8
                } else {
                    TexFormat::RGB8
                })
            },
        };
        let Some(source_format) = source_format else {
            return self.webgl_error(InvalidOperation);
        };
        let data_type = match validate_copy_tex_image_formats(source_format, internal_format) {
            Ok(data_type) => data_type,
            Err(error) => return self.webgl_error(error),
        };

        // NB: TexImage2D depth is always equal to 1
        if let Err(error) =
            texture.initialize(target, width, height, 1, internal_format, level, data_type)
        {
            self.webgl_error(error);
        }

        let msg = WebGLCommand::CopyTexImage2D(
            target.as_gl_constant(),
            level as i32,
            internal_format.as_gl_constant(),
            x,
            y,
            width as i32,
            height as i32,
            border as i32,
        );

        self.send_command(msg);

        if let Some(framebuffer) = self.bound_draw_framebuffer.get() {
            framebuffer.invalidate_texture(&texture);
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8>
    fn CopyTexSubImage2D(
        &self,
        target: u32,
        level: i32,
        xoffset: i32,
        yoffset: i32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) {
        if let Err(error) = self.validate_read_framebuffer() {
            return self.webgl_error(error);
        }

        // NB: We use a dummy (valid) format and border in order to reuse the
        // common validations, but this should have its own validator.
        let validator = CommonTexImage2DValidator::new(
            self,
            target,
            level,
            TexFormat::RGBA.as_gl_constant(),
            width,
            height,
            0,
        )
        .for_sub_image();
        let CommonTexImage2DValidatorResult {
            texture,
            target,
            level,
            width,
            height,
            ..
        } = match validator.validate() {
            Ok(result) => result,
            Err(_) => return,
        };

        let image_info = match texture.image_info_for_target(&target, level) {
            Some(info) => info,
            None => return self.webgl_error(InvalidOperation),
        };

        // GL_INVALID_VALUE is generated if:
        //   - xoffset or yoffset is less than 0
        //   - x offset plus the width is greater than the texture width
        //   - y offset plus the height is greater than the texture height
        if xoffset < 0 ||
            (xoffset as u32 + width) > image_info.width() ||
            yoffset < 0 ||
            (yoffset as u32 + height) > image_info.height()
        {
            self.webgl_error(InvalidValue);
            return;
        }

        let msg = WebGLCommand::CopyTexSubImage2D(
            target.as_gl_constant(),
            level as i32,
            xoffset,
            yoffset,
            x,
            y,
            width as i32,
            height as i32,
        );

        self.send_command(msg);
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.11>
    fn Clear(&self, mask: u32) {
        if let Err(error) = self.validate_framebuffer() {
            return self.webgl_error(error);
        }
        if mask &
            !(constants::DEPTH_BUFFER_BIT |
                constants::STENCIL_BUFFER_BIT |
                constants::COLOR_BUFFER_BIT) !=
            0
        {
            return self.webgl_error(InvalidValue);
        }
        // https://registry.khronos.org/webgl/specs/latest/2.0/#4.7.9
        if mask & constants::COLOR_BUFFER_BIT != 0 &&
            self.bound_draw_framebuffer
                .get()
                .is_some_and(|framebuffer| framebuffer.has_integer_color_draw_buffer())
        {
            return self.webgl_error(InvalidOperation);
        }

        self.send_command(WebGLCommand::Clear(mask));
        self.mark_as_dirty();
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn ClearColor(&self, red: f32, green: f32, blue: f32, alpha: f32) {
        self.current_clear_color.set((red, green, blue, alpha));
        self.send_command(WebGLCommand::ClearColor(red, green, blue, alpha));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn ClearDepth(&self, depth: f32) {
        self.send_command(WebGLCommand::ClearDepth(depth))
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn ClearStencil(&self, stencil: i32) {
        self.send_command(WebGLCommand::ClearStencil(stencil))
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn ColorMask(&self, r: bool, g: bool, b: bool, a: bool) {
        self.send_command(WebGLCommand::ColorMask(r, g, b, a))
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn CullFace(&self, mode: u32) {
        match mode {
            constants::FRONT | constants::BACK | constants::FRONT_AND_BACK => {
                self.send_command(WebGLCommand::CullFace(mode))
            },
            _ => self.webgl_error(InvalidEnum),
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn FrontFace(&self, mode: u32) {
        match mode {
            constants::CW | constants::CCW => self.send_command(WebGLCommand::FrontFace(mode)),
            _ => self.webgl_error(InvalidEnum),
        }
    }
    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn DepthFunc(&self, func: u32) {
        match func {
            constants::NEVER |
            constants::LESS |
            constants::EQUAL |
            constants::LEQUAL |
            constants::GREATER |
            constants::NOTEQUAL |
            constants::GEQUAL |
            constants::ALWAYS => self.send_command(WebGLCommand::DepthFunc(func)),
            _ => self.webgl_error(InvalidEnum),
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn DepthMask(&self, flag: bool) {
        self.send_command(WebGLCommand::DepthMask(flag))
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn DepthRange(&self, near: f32, far: f32) {
        // https://www.khronos.org/registry/webgl/specs/latest/1.0/#VIEWPORT_DEPTH_RANGE
        if near > far {
            return self.webgl_error(InvalidOperation);
        }
        self.send_command(WebGLCommand::DepthRange(near, far))
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn Enable(&self, cap: u32) {
        let changed = match self.capabilities.set(cap, true) {
            Ok(changed) => changed,
            Err(error) => return self.webgl_error(error),
        };
        if changed {
            self.send_command(WebGLCommand::Enable(cap));
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn Disable(&self, cap: u32) {
        let changed = match self.capabilities.set(cap, false) {
            Ok(changed) => changed,
            Err(error) => return self.webgl_error(error),
        };
        if changed {
            self.send_command(WebGLCommand::Disable(cap));
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn CompileShader(&self, shader: &WebGLShader) {
        if let Err(error) = self.validate_ownership(shader) {
            return self.webgl_error(error);
        }
        if let Err(error) = shader.compile(
            self.api_type,
            self.webgl_version,
            self.glsl_version,
            &self.limits,
            &self.extension_manager,
        ) {
            self.webgl_error(error);
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.5>
    fn CreateBuffer(&self, cx: &mut JSContext) -> Option<DomRoot<WebGLBuffer>> {
        WebGLBuffer::maybe_new(cx, self)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.6>
    fn CreateFramebuffer(&self, cx: &mut JSContext) -> Option<DomRoot<WebGLFramebuffer>> {
        WebGLFramebuffer::maybe_new(cx, self)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.7>
    fn CreateRenderbuffer(&self, cx: &mut JSContext) -> Option<DomRoot<WebGLRenderbuffer>> {
        WebGLRenderbuffer::maybe_new(cx, self)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8>
    fn CreateTexture(&self, cx: &mut JSContext) -> Option<DomRoot<WebGLTexture>> {
        WebGLTexture::maybe_new(cx, self)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn CreateProgram(&self, cx: &mut JSContext) -> Option<DomRoot<WebGLProgram>> {
        WebGLProgram::maybe_new(cx, self)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn CreateShader(&self, cx: &mut JSContext, shader_type: u32) -> Option<DomRoot<WebGLShader>> {
        match shader_type {
            constants::VERTEX_SHADER | constants::FRAGMENT_SHADER => {},
            _ => {
                self.webgl_error(InvalidEnum);
                return None;
            },
        }
        WebGLShader::maybe_new(cx, self, shader_type)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.5>
    fn DeleteBuffer(&self, cx: &mut JSContext, buffer: Option<&WebGLBuffer>) {
        let buffer = match buffer {
            Some(buffer) => buffer,
            None => return,
        };
        if let Err(error) = self.validate_ownership(buffer) {
            return self.webgl_error(error);
        }
        if buffer.is_marked_for_deletion() {
            return;
        }
        self.current_vao(cx).unbind_buffer(buffer);
        if self.bound_buffer_array.get().is_some_and(|b| buffer == &*b) {
            self.bound_buffer_array.set(None);
            buffer.decrement_attached_counter(Operation::Infallible);
        }
        buffer.mark_for_deletion(Operation::Infallible);
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.6>
    fn DeleteFramebuffer(&self, framebuffer: Option<&WebGLFramebuffer>) {
        if let Some(framebuffer) = framebuffer {
            // https://immersive-web.github.io/webxr/#opaque-framebuffer
            // Can opaque framebuffers be deleted?
            // https://github.com/immersive-web/webxr/issues/855
            if let Err(error) = framebuffer.validate_transparent() {
                return self.webgl_error(error);
            }
            if let Err(error) = self.validate_ownership(framebuffer) {
                return self.webgl_error(error);
            }
            if let Some(bound_object) = self.bound_draw_framebuffer.get() &&
                bound_object.id() == framebuffer.id()
            {
                self.bound_draw_framebuffer.set(None);
                self.send_command(WebGLCommand::BindFramebuffer(
                    framebuffer.target().unwrap(),
                    WebGLFramebufferBindingRequest::Default,
                ));
            }
            framebuffer.delete(Operation::Infallible)
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.7>
    fn DeleteRenderbuffer(&self, renderbuffer: Option<&WebGLRenderbuffer>) {
        if let Some(renderbuffer) = renderbuffer {
            if let Err(error) = self.validate_ownership(renderbuffer) {
                return self.webgl_error(error);
            }
            if let Some(bound_object) = self.bound_renderbuffer.get() &&
                bound_object.id() == renderbuffer.id()
            {
                self.bound_renderbuffer.set(None);
                self.send_command(WebGLCommand::BindRenderbuffer(
                    constants::RENDERBUFFER,
                    None,
                ));
            }
            renderbuffer.delete(Operation::Infallible)
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8>
    fn DeleteTexture(&self, texture: Option<&WebGLTexture>) {
        if let Some(texture) = texture {
            if let Err(error) = self.validate_ownership(texture) {
                return self.webgl_error(error);
            }

            // From the GLES 2.0.25 spec, page 85:
            //
            //     "If a texture that is currently bound to one of the targets
            //      TEXTURE_2D, or TEXTURE_CUBE_MAP is deleted, it is as though
            //      BindTexture had been executed with the same target and texture
            //      zero."
            //
            // The same texture may be bound to multiple texture units.
            let mut active_unit_enum = self.textures.active_unit_enum();
            for (unit_enum, slot) in self.textures.iter() {
                if let Some(target) = slot.unbind(texture) {
                    if unit_enum != active_unit_enum {
                        self.send_command(WebGLCommand::ActiveTexture(unit_enum));
                        active_unit_enum = unit_enum;
                    }
                    self.send_command(WebGLCommand::BindTexture(target, None));
                }
            }

            // Restore bound texture unit if it has been changed.
            if active_unit_enum != self.textures.active_unit_enum() {
                self.send_command(WebGLCommand::ActiveTexture(
                    self.textures.active_unit_enum(),
                ));
            }

            texture.delete(Operation::Infallible)
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn DeleteProgram(&self, program: Option<&WebGLProgram>) {
        if let Some(program) = program {
            if let Err(error) = self.validate_ownership(program) {
                return self.webgl_error(error);
            }
            program.mark_for_deletion(Operation::Infallible)
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn DeleteShader(&self, shader: Option<&WebGLShader>) {
        if let Some(shader) = shader {
            if let Err(error) = self.validate_ownership(shader) {
                return self.webgl_error(error);
            }
            shader.mark_for_deletion(Operation::Infallible)
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.11>
    fn DrawArrays(&self, cx: &mut JSContext, mode: u32, first: i32, count: i32) {
        if let Err(error) = self.draw_arrays_instanced(cx, mode, first, count, 1) {
            self.webgl_error(error);
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.11>
    fn DrawElements(&self, cx: &mut JSContext, mode: u32, count: i32, type_: u32, offset: i64) {
        if let Err(error) = self.draw_elements_instanced(cx, mode, count, type_, offset, 1) {
            self.webgl_error(error);
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn EnableVertexAttribArray(&self, cx: &mut JSContext, attrib_id: u32) {
        if attrib_id >= self.limits.max_vertex_attribs {
            return self.webgl_error(InvalidValue);
        }
        match self.webgl_version() {
            WebGLVersion::WebGL1 => self
                .current_vao(cx)
                .enabled_vertex_attrib_array(attrib_id, true),
            WebGLVersion::WebGL2 => self
                .current_vao_webgl2(cx)
                .enabled_vertex_attrib_array(attrib_id, true),
        };
        self.send_command(WebGLCommand::EnableVertexAttribArray(attrib_id));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn DisableVertexAttribArray(&self, cx: &mut JSContext, attrib_id: u32) {
        if attrib_id >= self.limits.max_vertex_attribs {
            return self.webgl_error(InvalidValue);
        }
        match self.webgl_version() {
            WebGLVersion::WebGL1 => self
                .current_vao(cx)
                .enabled_vertex_attrib_array(attrib_id, false),
            WebGLVersion::WebGL2 => self
                .current_vao_webgl2(cx)
                .enabled_vertex_attrib_array(attrib_id, false),
        };
        self.send_command(WebGLCommand::DisableVertexAttribArray(attrib_id));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn GetActiveUniform(
        &self,
        cx: &mut JSContext,
        program: &WebGLProgram,
        index: u32,
    ) -> Option<DomRoot<WebGLActiveInfo>> {
        if let Err(error) = self.validate_ownership(program) {
            self.webgl_error(error);
            return None;
        }
        match program.get_active_uniform(cx, index) {
            Ok(ret) => Some(ret),
            Err(e) => {
                self.webgl_error(e);
                None
            },
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn GetActiveAttrib(
        &self,
        cx: &mut JSContext,
        program: &WebGLProgram,
        index: u32,
    ) -> Option<DomRoot<WebGLActiveInfo>> {
        if let Err(error) = self.validate_ownership(program) {
            self.webgl_error(error);
            return None;
        }
        match program.get_active_attrib(cx, index) {
            Ok(info) => Some(info),
            Err(error) => {
                self.webgl_error(error);
                None
            },
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn GetAttribLocation(&self, program: &WebGLProgram, name: DOMString) -> i32 {
        if let Err(error) = self.validate_ownership(program) {
            self.webgl_error(error);
            return -1;
        }
        match program.get_attrib_location(name) {
            Ok(location) => location,
            Err(error) => {
                self.webgl_error(error);
                -1
            },
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.6>
    fn GetFramebufferAttachmentParameter(
        &self,
        cx: &mut JSContext,
        target: u32,
        attachment: u32,
        pname: u32,
        mut retval: MutableHandleValue,
    ) {
        // Check if currently bound framebuffer is non-zero as per spec.
        if let Some(fb) = self.bound_draw_framebuffer.get() {
            // Opaque framebuffers cannot have their attachments inspected
            // https://immersive-web.github.io/webxr/#opaque-framebuffer
            if let Err(error) = fb.validate_transparent() {
                self.webgl_error(error);
                return retval.set(NullValue());
            }
        } else {
            self.webgl_error(InvalidOperation);
            return retval.set(NullValue());
        }

        // Note: commented out stuff is for the WebGL2 standard.
        let target_matches = match target {
            // constants::READ_FRAMEBUFFER |
            // constants::DRAW_FRAMEBUFFER => true,
            constants::FRAMEBUFFER => true,
            _ => false,
        };
        let attachment_matches = match attachment {
            // constants::MAX_COLOR_ATTACHMENTS ... gl::COLOR_ATTACHMENT0 |
            // constants::BACK |
            constants::COLOR_ATTACHMENT0 |
            constants::DEPTH_STENCIL_ATTACHMENT |
            constants::DEPTH_ATTACHMENT |
            constants::STENCIL_ATTACHMENT => true,
            _ => false,
        };
        let pname_matches = match pname {
            // constants::FRAMEBUFFER_ATTACHMENT_ALPHA_SIZE |
            // constants::FRAMEBUFFER_ATTACHMENT_BLUE_SIZE |
            // constants::FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING |
            // constants::FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE |
            // constants::FRAMEBUFFER_ATTACHMENT_DEPTH_SIZE |
            // constants::FRAMEBUFFER_ATTACHMENT_GREEN_SIZE |
            // constants::FRAMEBUFFER_ATTACHMENT_RED_SIZE |
            // constants::FRAMEBUFFER_ATTACHMENT_STENCIL_SIZE |
            // constants::FRAMEBUFFER_ATTACHMENT_TEXTURE_LAYER |
            constants::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME |
            constants::FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE |
            constants::FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE |
            constants::FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL => true,
            _ => false,
        };

        let bound_attachment_matches = match self
            .bound_draw_framebuffer
            .get()
            .unwrap()
            .attachment(attachment)
        {
            Some(attachment_root) => match attachment_root {
                WebGLFramebufferAttachmentRoot::Renderbuffer(_) => matches!(
                    pname,
                    constants::FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE |
                        constants::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME
                ),
                WebGLFramebufferAttachmentRoot::Texture(_) => matches!(
                    pname,
                    constants::FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE |
                        constants::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME |
                        constants::FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL |
                        constants::FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE
                ),
            },
            _ => matches!(pname, constants::FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE),
        };

        if !target_matches || !attachment_matches || !pname_matches || !bound_attachment_matches {
            self.webgl_error(InvalidEnum);
            return retval.set(NullValue());
        }

        // From the GLES2 spec:
        //
        //     If the value of FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE is NONE,
        //     then querying any other pname will generate INVALID_ENUM.
        //
        // otherwise, return `WebGLRenderbuffer` or `WebGLTexture` dom object
        if pname == constants::FRAMEBUFFER_ATTACHMENT_OBJECT_NAME {
            // if fb is None, an INVALID_OPERATION is returned
            // at the beggining of the function, so `.unwrap()` will never panic
            let fb = self.bound_draw_framebuffer.get().unwrap();
            if let Some(webgl_attachment) = fb.attachment(attachment) {
                match webgl_attachment {
                    WebGLFramebufferAttachmentRoot::Renderbuffer(rb) => {
                        rb.to_jsval(cx, retval);
                        return;
                    },
                    WebGLFramebufferAttachmentRoot::Texture(texture) => {
                        texture.to_jsval(cx, retval);
                        return;
                    },
                }
            }
            self.webgl_error(InvalidEnum);
            return retval.set(NullValue());
        }

        let (sender, receiver) = webgl_channel().unwrap();
        self.send_command(WebGLCommand::GetFramebufferAttachmentParameter(
            target, attachment, pname, sender,
        ));

        retval.set(Int32Value(receiver.recv().unwrap()))
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.7>
    fn GetRenderbufferParameter(
        &self,
        _cx: &mut JSContext,
        target: u32,
        pname: u32,
        mut retval: MutableHandleValue,
    ) {
        // We do not check to see if the renderbuffer came from an opaque framebuffer
        // https://github.com/immersive-web/webxr/issues/862
        let target_matches = target == constants::RENDERBUFFER;

        let pname_matches = matches!(
            pname,
            constants::RENDERBUFFER_WIDTH |
                constants::RENDERBUFFER_HEIGHT |
                constants::RENDERBUFFER_INTERNAL_FORMAT |
                constants::RENDERBUFFER_RED_SIZE |
                constants::RENDERBUFFER_GREEN_SIZE |
                constants::RENDERBUFFER_BLUE_SIZE |
                constants::RENDERBUFFER_ALPHA_SIZE |
                constants::RENDERBUFFER_DEPTH_SIZE |
                constants::RENDERBUFFER_STENCIL_SIZE
        );

        if !target_matches || !pname_matches {
            self.webgl_error(InvalidEnum);
            return retval.set(NullValue());
        }

        if self.bound_renderbuffer.get().is_none() {
            self.webgl_error(InvalidOperation);
            return retval.set(NullValue());
        }

        let result = if pname == constants::RENDERBUFFER_INTERNAL_FORMAT {
            let rb = self.bound_renderbuffer.get().unwrap();
            rb.internal_format() as i32
        } else {
            let (sender, receiver) = webgl_channel().unwrap();
            self.send_command(WebGLCommand::GetRenderbufferParameter(
                target, pname, sender,
            ));
            receiver.recv().unwrap()
        };

        retval.set(Int32Value(result))
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn GetProgramInfoLog(&self, program: &WebGLProgram) -> Option<DOMString> {
        if let Err(error) = self.validate_ownership(program) {
            self.webgl_error(error);
            return None;
        }
        match program.get_info_log() {
            Ok(value) => Some(DOMString::from(value)),
            Err(e) => {
                self.webgl_error(e);
                None
            },
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn GetProgramParameter(
        &self,
        _cx: &mut JSContext,
        program: &WebGLProgram,
        param: u32,
        mut retval: MutableHandleValue,
    ) {
        if let Err(error) = self.validate_ownership(program) {
            self.webgl_error(error);
            return retval.set(NullValue());
        }
        if program.is_deleted() {
            self.webgl_error(InvalidOperation);
            return retval.set(NullValue());
        }
        retval.set(match param {
            constants::DELETE_STATUS => BooleanValue(program.is_marked_for_deletion()),
            constants::LINK_STATUS => BooleanValue(program.is_linked()),
            constants::VALIDATE_STATUS => {
                // FIXME(nox): This could be cached on the DOM side when we call validateProgram
                // but I'm not sure when the value should be reset.
                let (sender, receiver) = webgl_channel().unwrap();
                self.send_command(WebGLCommand::GetProgramValidateStatus(program.id(), sender));
                BooleanValue(receiver.recv().unwrap())
            },
            constants::ATTACHED_SHADERS => {
                Int32Value(program.attached_shader_count().unwrap_or(0) as i32)
            },
            constants::ACTIVE_ATTRIBUTES => Int32Value(program.active_attribs().len() as i32),
            constants::ACTIVE_UNIFORMS => Int32Value(program.active_uniforms().len() as i32),
            _ => {
                self.webgl_error(InvalidEnum);
                NullValue()
            },
        })
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn GetShaderInfoLog(&self, shader: &WebGLShader) -> Option<DOMString> {
        if let Err(error) = self.validate_ownership(shader) {
            self.webgl_error(error);
            return None;
        }
        Some(shader.info_log())
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn GetShaderParameter(
        &self,
        _cx: &mut JSContext,
        shader: &WebGLShader,
        param: u32,
        mut retval: MutableHandleValue,
    ) {
        if let Err(error) = self.validate_ownership(shader) {
            self.webgl_error(error);
            return retval.set(NullValue());
        }
        if shader.is_deleted() {
            self.webgl_error(InvalidValue);
            return retval.set(NullValue());
        }
        retval.set(match param {
            constants::DELETE_STATUS => BooleanValue(shader.is_marked_for_deletion()),
            constants::COMPILE_STATUS => BooleanValue(shader.successfully_compiled()),
            constants::SHADER_TYPE => UInt32Value(shader.gl_type()),
            _ => {
                self.webgl_error(InvalidEnum);
                NullValue()
            },
        })
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn GetShaderPrecisionFormat(
        &self,
        cx: &mut JSContext,
        shader_type: u32,
        precision_type: u32,
    ) -> Option<DomRoot<WebGLShaderPrecisionFormat>> {
        match shader_type {
            constants::FRAGMENT_SHADER | constants::VERTEX_SHADER => (),
            _ => {
                self.webgl_error(InvalidEnum);
                return None;
            },
        }

        match precision_type {
            constants::LOW_FLOAT |
            constants::MEDIUM_FLOAT |
            constants::HIGH_FLOAT |
            constants::LOW_INT |
            constants::MEDIUM_INT |
            constants::HIGH_INT => (),
            _ => {
                self.webgl_error(InvalidEnum);
                return None;
            },
        }

        let (sender, receiver) = webgl_channel().unwrap();
        self.send_command(WebGLCommand::GetShaderPrecisionFormat(
            shader_type,
            precision_type,
            sender,
        ));

        let (range_min, range_max, precision) = receiver.recv().unwrap();
        Some(WebGLShaderPrecisionFormat::new(
            cx,
            &self.global(),
            range_min,
            range_max,
            precision,
        ))
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn GetUniformLocation(
        &self,
        cx: &mut JSContext,
        program: &WebGLProgram,
        name: DOMString,
    ) -> Option<DomRoot<WebGLUniformLocation>> {
        if let Err(error) = self.validate_ownership(program) {
            self.webgl_error(error);
            return None;
        }
        match program.get_uniform_location(cx, name) {
            Ok(location) => location,
            Err(error) => {
                self.webgl_error(error);
                None
            },
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn GetVertexAttrib(
        &self,
        cx: &mut JSContext,
        index: u32,
        param: u32,
        mut retval: MutableHandleValue,
    ) {
        let mut get_attrib = |cx: &mut JSContext, data: Ref<'_, VertexAttribData>| {
            if param == constants::CURRENT_VERTEX_ATTRIB {
                let attrib = self.current_vertex_attribs.borrow()[index as usize];
                match attrib {
                    VertexAttrib::Float(x, y, z, w) => {
                        let value = [x, y, z, w];
                        rooted!(&in(cx) let mut result = ptr::null_mut::<JSObject>());
                        create_buffer_source::<Float32>(cx, &value, result.handle_mut()).unwrap();
                        return retval.set(ObjectValue(result.get()));
                    },
                    VertexAttrib::Int(x, y, z, w) => {
                        let value = [x, y, z, w];
                        rooted!(&in(cx) let mut result = ptr::null_mut::<JSObject>());
                        create_buffer_source::<Int32>(cx, &value, result.handle_mut()).unwrap();
                        return retval.set(ObjectValue(result.get()));
                    },
                    VertexAttrib::Uint(x, y, z, w) => {
                        let value = [x, y, z, w];
                        rooted!(&in(cx) let mut result = ptr::null_mut::<JSObject>());
                        create_buffer_source::<Uint32>(cx, &value, result.handle_mut()).unwrap();
                        return retval.set(ObjectValue(result.get()));
                    },
                };
            }
            if !self
                .extension_manager
                .is_get_vertex_attrib_name_enabled(param)
            {
                self.webgl_error(WebGLError::InvalidEnum);
                return retval.set(NullValue());
            }

            match param {
                constants::VERTEX_ATTRIB_ARRAY_ENABLED => {
                    retval.set(BooleanValue(data.enabled_as_array))
                },
                constants::VERTEX_ATTRIB_ARRAY_SIZE => retval.set(Int32Value(data.size as i32)),
                constants::VERTEX_ATTRIB_ARRAY_TYPE => retval.set(Int32Value(data.type_ as i32)),
                constants::VERTEX_ATTRIB_ARRAY_NORMALIZED => {
                    retval.set(BooleanValue(data.kind.is_normalized()))
                },
                constants::VERTEX_ATTRIB_ARRAY_STRIDE => retval.set(Int32Value(data.stride as i32)),
                constants::VERTEX_ATTRIB_ARRAY_BUFFER_BINDING => {
                    if let Some(buffer) = data.buffer() {
                        buffer.to_jsval(cx, retval.reborrow());
                    } else {
                        retval.set(NullValue());
                    }
                },
                ANGLEInstancedArraysConstants::VERTEX_ATTRIB_ARRAY_DIVISOR_ANGLE => {
                    retval.set(UInt32Value(data.divisor))
                },
                WebGL2RenderingContextConstants::VERTEX_ATTRIB_ARRAY_INTEGER
                    if self.webgl_version() == WebGLVersion::WebGL2 =>
                {
                    retval.set(BooleanValue(data.kind.is_integer()))
                },
                _ => {
                    self.webgl_error(InvalidEnum);
                    retval.set(NullValue())
                },
            }
        };

        match self.webgl_version() {
            WebGLVersion::WebGL1 => {
                let current_vao = self.current_vao(cx);
                let Some(data) = current_vao.get_vertex_attrib(index) else {
                    self.webgl_error(InvalidValue);
                    return retval.set(NullValue());
                };
                get_attrib(cx, data)
            },
            WebGLVersion::WebGL2 => {
                let current_vao = self.current_vao_webgl2(cx);
                let Some(data) = current_vao.get_vertex_attrib(index) else {
                    self.webgl_error(InvalidValue);
                    return retval.set(NullValue());
                };
                get_attrib(cx, data)
            },
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn GetVertexAttribOffset(&self, cx: &mut JSContext, index: u32, pname: u32) -> i64 {
        if pname != constants::VERTEX_ATTRIB_ARRAY_POINTER {
            self.webgl_error(InvalidEnum);
            return 0;
        }
        match self.webgl_version() {
            WebGLVersion::WebGL1 => {
                let current_vao = self.current_vao(cx);
                let Some(data) = current_vao.get_vertex_attrib(index) else {
                    self.webgl_error(InvalidValue);
                    return 0;
                };
                data.offset as i64
            },
            WebGLVersion::WebGL2 => {
                let current_vao = self.current_vao_webgl2(cx);
                let Some(data) = current_vao.get_vertex_attrib(index) else {
                    self.webgl_error(InvalidValue);
                    return 0;
                };
                data.offset as i64
            },
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn Hint(&self, target: u32, mode: u32) {
        if target != constants::GENERATE_MIPMAP_HINT &&
            !self.extension_manager.is_hint_target_enabled(target)
        {
            return self.webgl_error(InvalidEnum);
        }

        match mode {
            constants::FASTEST | constants::NICEST | constants::DONT_CARE => (),

            _ => return self.webgl_error(InvalidEnum),
        }

        self.send_command(WebGLCommand::Hint(target, mode));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.5>
    fn IsBuffer(&self, buffer: Option<&WebGLBuffer>) -> bool {
        buffer.is_some_and(|buf| {
            self.validate_ownership(buf).is_ok() && buf.target().is_some() && !buf.is_deleted()
        })
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn IsEnabled(&self, cap: u32) -> bool {
        match self.capabilities.is_enabled(cap) {
            Ok(enabled) => enabled,
            Err(error) => {
                self.webgl_error(error);
                false
            },
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.6>
    fn IsFramebuffer(&self, frame_buffer: Option<&WebGLFramebuffer>) -> bool {
        frame_buffer.is_some_and(|buf| {
            self.validate_ownership(buf).is_ok() && buf.target().is_some() && !buf.is_deleted()
        })
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn IsProgram(&self, program: Option<&WebGLProgram>) -> bool {
        program.is_some_and(|p| self.validate_ownership(p).is_ok() && !p.is_deleted())
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.7>
    fn IsRenderbuffer(&self, render_buffer: Option<&WebGLRenderbuffer>) -> bool {
        render_buffer.is_some_and(|buf| {
            self.validate_ownership(buf).is_ok() && buf.ever_bound() && !buf.is_deleted()
        })
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn IsShader(&self, shader: Option<&WebGLShader>) -> bool {
        shader.is_some_and(|s| self.validate_ownership(s).is_ok() && !s.is_deleted())
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8>
    fn IsTexture(&self, texture: Option<&WebGLTexture>) -> bool {
        texture.is_some_and(|tex| {
            self.validate_ownership(tex).is_ok() && tex.target().is_some() && !tex.is_invalid()
        })
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn LineWidth(&self, width: f32) {
        if width.is_nan() || width <= 0f32 {
            return self.webgl_error(InvalidValue);
        }

        self.send_command(WebGLCommand::LineWidth(width))
    }

    /// NOTE: Usage of this function could affect rendering while we keep using
    ///   readback to render to the page.
    ///
    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn PixelStorei(&self, param_name: u32, param_value: i32) {
        let mut texture_settings = self.texture_unpacking_settings.get();
        match param_name {
            constants::UNPACK_FLIP_Y_WEBGL => {
                texture_settings.set(TextureUnpacking::FLIP_Y_AXIS, param_value != 0);
            },
            constants::UNPACK_PREMULTIPLY_ALPHA_WEBGL => {
                texture_settings.set(TextureUnpacking::PREMULTIPLY_ALPHA, param_value != 0);
            },
            constants::UNPACK_COLORSPACE_CONVERSION_WEBGL => {
                let convert = match param_value as u32 {
                    constants::BROWSER_DEFAULT_WEBGL => true,
                    constants::NONE => false,
                    _ => return self.webgl_error(InvalidEnum),
                };
                texture_settings.set(TextureUnpacking::CONVERT_COLORSPACE, convert);
            },
            constants::UNPACK_ALIGNMENT => {
                match param_value {
                    1 | 2 | 4 | 8 => (),
                    _ => return self.webgl_error(InvalidValue),
                }
                self.texture_unpacking_alignment.set(param_value as u32);
                return;
            },
            constants::PACK_ALIGNMENT => {
                match param_value {
                    1 | 2 | 4 | 8 => (),
                    _ => return self.webgl_error(InvalidValue),
                }
                // We never actually change the actual value on the GL side
                // because it's better to receive the pixels without the padding
                // and then write the result at the right place in ReadPixels.
                self.texture_packing_alignment.set(param_value as u8);
                return;
            },
            _ => return self.webgl_error(InvalidEnum),
        }
        self.texture_unpacking_settings.set(texture_settings);
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn PolygonOffset(&self, factor: f32, units: f32) {
        self.send_command(WebGLCommand::PolygonOffset(factor, units))
    }

    // https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.12
    fn ReadPixels(
        &self,
        no_gc: &NoGC,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        format: u32,
        pixel_type: u32,
        mut pixels: CustomAutoRooterGuard<Option<ArrayBufferView>>,
    ) {
        if let Err(error) = self.validate_read_framebuffer() {
            return self.webgl_error(error);
        }

        let Some(pixels) = pixels.as_mut() else {
            return self.webgl_error(InvalidValue);
        };

        if width < 0 || height < 0 {
            return self.webgl_error(InvalidValue);
        }

        if format != constants::RGBA || pixel_type != constants::UNSIGNED_BYTE {
            return self.webgl_error(InvalidOperation);
        }

        if pixels.get_array_type() != Type::Uint8 {
            return self.webgl_error(InvalidOperation);
        }

        let Some((fb_width, fb_height)) = self.get_current_framebuffer_size() else {
            return self.webgl_error(InvalidOperation);
        };

        if width == 0 || height == 0 {
            return;
        }

        let bytes_per_pixel = 4;

        let Some(row_len) = width.checked_mul(bytes_per_pixel) else {
            return self.webgl_error(InvalidOperation);
        };

        let pack_alignment = self.texture_packing_alignment.get() as i32;
        let dest_padding = match row_len % pack_alignment {
            0 => 0,
            remainder => pack_alignment - remainder,
        };
        let dest_stride = row_len + dest_padding;

        let Some(full_rows_len) = dest_stride.checked_mul(height - 1) else {
            return self.webgl_error(InvalidOperation);
        };

        let Some(required_dest_len) = full_rows_len.checked_add(row_len) else {
            return self.webgl_error(InvalidOperation);
        };

        let dest = pixels.as_mut_slice_safe(no_gc).unwrap_or(&mut []);
        if dest.len() < required_dest_len as usize {
            return self.webgl_error(InvalidOperation);
        }

        let src_origin = Point2D::new(x, y);
        let src_size = Size2D::new(width as u32, height as u32);
        let fb_size = Size2D::new(fb_width as u32, fb_height as u32);
        let src_rect = match pixels::clip(src_origin, src_size.to_u32(), fb_size.to_u32()) {
            Some(rect) => rect,
            None => return,
        };

        // Note: we're casting a Rect<u64> back into a Rect<u32> here, but it's okay because
        //  it used u32 data types to begin with. It just got converted to Rect<u64> in
        //  pixels::clip
        let src_rect = src_rect.to_u32();

        let mut dest_offset = 0;
        if x < 0 {
            dest_offset += -x * bytes_per_pixel;
        }
        if y < 0 {
            dest_offset += -y * row_len;
        }

        let (sender, receiver) = generic_channel::channel().unwrap();
        self.send_command(WebGLCommand::ReadPixels(
            src_rect, format, pixel_type, sender,
        ));
        let (src, _) = receiver.recv().unwrap();

        let src_row_len = src_rect.size.width as usize * bytes_per_pixel as usize;
        for i in 0..src_rect.size.height {
            let dest_start = dest_offset as usize + i as usize * dest_stride as usize;
            let dest_end = dest_start + src_row_len;
            let src_start = i as usize * src_row_len;
            let src_end = src_start + src_row_len;
            dest[dest_start..dest_end].copy_from_slice(&src[src_start..src_end]);
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn SampleCoverage(&self, value: f32, invert: bool) {
        self.send_command(WebGLCommand::SampleCoverage(value, invert));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.4>
    fn Scissor(&self, x: i32, y: i32, width: i32, height: i32) {
        if width < 0 || height < 0 {
            return self.webgl_error(InvalidValue);
        }

        let width = width as u32;
        let height = height as u32;

        self.current_scissor.set((x, y, width, height));
        self.send_command(WebGLCommand::Scissor(x, y, width, height));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn StencilFunc(&self, func: u32, ref_: i32, mask: u32) {
        if !is_stencil_func(func) {
            return self.webgl_error(InvalidEnum);
        }
        self.update_stencil_face(constants::FRONT_AND_BACK, |state| {
            state.func_ref = ref_;
            state.func_mask = mask;
        });
        self.send_command(WebGLCommand::StencilFunc(func, ref_, mask));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn StencilFuncSeparate(&self, face: u32, func: u32, ref_: i32, mask: u32) {
        if !is_stencil_func(func) || !is_stencil_face(face) {
            return self.webgl_error(InvalidEnum);
        }
        self.update_stencil_face(face, |state| {
            state.func_ref = ref_;
            state.func_mask = mask;
        });
        self.send_command(WebGLCommand::StencilFuncSeparate(face, func, ref_, mask));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn StencilMask(&self, mask: u32) {
        self.update_stencil_face(constants::FRONT_AND_BACK, |state| {
            state.write_mask = mask;
        });
        self.send_command(WebGLCommand::StencilMask(mask));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn StencilMaskSeparate(&self, face: u32, mask: u32) {
        if !is_stencil_face(face) {
            return self.webgl_error(InvalidEnum);
        }
        self.update_stencil_face(face, |state| {
            state.write_mask = mask;
        });
        self.send_command(WebGLCommand::StencilMaskSeparate(face, mask));
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn StencilOp(&self, fail: u32, zfail: u32, zpass: u32) {
        if self.validate_stencil_actions(fail) &&
            self.validate_stencil_actions(zfail) &&
            self.validate_stencil_actions(zpass)
        {
            self.send_command(WebGLCommand::StencilOp(fail, zfail, zpass));
        } else {
            self.webgl_error(InvalidEnum)
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.3>
    fn StencilOpSeparate(&self, face: u32, fail: u32, zfail: u32, zpass: u32) {
        match face {
            constants::FRONT | constants::BACK | constants::FRONT_AND_BACK => (),
            _ => return self.webgl_error(InvalidEnum),
        }

        if self.validate_stencil_actions(fail) &&
            self.validate_stencil_actions(zfail) &&
            self.validate_stencil_actions(zpass)
        {
            self.send_command(WebGLCommand::StencilOpSeparate(face, fail, zfail, zpass))
        } else {
            self.webgl_error(InvalidEnum)
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn LinkProgram(&self, program: &WebGLProgram) {
        if let Err(error) = self.validate_ownership(program) {
            return self.webgl_error(error);
        }
        if program.is_deleted() {
            return self.webgl_error(InvalidValue);
        }
        if let Err(error) = program.link() {
            self.webgl_error(error);
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn ShaderSource(&self, shader: &WebGLShader, source: DOMString) {
        if let Err(error) = self.validate_ownership(shader) {
            return self.webgl_error(error);
        }
        shader.set_source(source)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn GetShaderSource(&self, shader: &WebGLShader) -> Option<DOMString> {
        if let Err(error) = self.validate_ownership(shader) {
            self.webgl_error(error);
            return None;
        }
        Some(shader.source())
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform1f(&self, location: Option<&WebGLUniformLocation>, val: f32) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL | constants::FLOAT => {},
                _ => return Err(InvalidOperation),
            }
            self.send_command(WebGLCommand::Uniform1f(location.id(), val));
            Ok(())
        });
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform1i(&self, location: Option<&WebGLUniformLocation>, val: i32) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL | constants::INT => {},
                constants::SAMPLER_2D |
                WebGL2RenderingContextConstants::SAMPLER_3D |
                WebGL2RenderingContextConstants::SAMPLER_2D_ARRAY |
                constants::SAMPLER_CUBE => {
                    if val < 0 || val as u32 >= self.limits.max_combined_texture_image_units {
                        return Err(InvalidValue);
                    }
                },
                _ => return Err(InvalidOperation),
            }
            self.send_command(WebGLCommand::Uniform1i(location.id(), val));
            Ok(())
        });
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform1iv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Int32ArrayOrLongSequence,
    ) {
        self.uniform1iv(no_gc, location, val, 0, 0)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform1fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Float32ArrayOrUnrestrictedFloatSequence,
    ) {
        self.uniform1fv(no_gc, location, val, 0, 0)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform2f(&self, location: Option<&WebGLUniformLocation>, x: f32, y: f32) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL_VEC2 | constants::FLOAT_VEC2 => {},
                _ => return Err(InvalidOperation),
            }
            self.send_command(WebGLCommand::Uniform2f(location.id(), x, y));
            Ok(())
        });
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform2fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Float32ArrayOrUnrestrictedFloatSequence,
    ) {
        self.uniform2fv(no_gc, location, val, 0, 0)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform2i(&self, location: Option<&WebGLUniformLocation>, x: i32, y: i32) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL_VEC2 | constants::INT_VEC2 => {},
                _ => return Err(InvalidOperation),
            }
            self.send_command(WebGLCommand::Uniform2i(location.id(), x, y));
            Ok(())
        });
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform2iv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Int32ArrayOrLongSequence,
    ) {
        self.uniform2iv(no_gc, location, val, 0, 0)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform3f(&self, location: Option<&WebGLUniformLocation>, x: f32, y: f32, z: f32) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL_VEC3 | constants::FLOAT_VEC3 => {},
                _ => return Err(InvalidOperation),
            }
            self.send_command(WebGLCommand::Uniform3f(location.id(), x, y, z));
            Ok(())
        });
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform3fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Float32ArrayOrUnrestrictedFloatSequence,
    ) {
        self.uniform3fv(no_gc, location, val, 0, 0)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform3i(&self, location: Option<&WebGLUniformLocation>, x: i32, y: i32, z: i32) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL_VEC3 | constants::INT_VEC3 => {},
                _ => return Err(InvalidOperation),
            }
            self.send_command(WebGLCommand::Uniform3i(location.id(), x, y, z));
            Ok(())
        });
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform3iv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Int32ArrayOrLongSequence,
    ) {
        self.uniform3iv(no_gc, location, val, 0, 0)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform4i(&self, location: Option<&WebGLUniformLocation>, x: i32, y: i32, z: i32, w: i32) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL_VEC4 | constants::INT_VEC4 => {},
                _ => return Err(InvalidOperation),
            }
            self.send_command(WebGLCommand::Uniform4i(location.id(), x, y, z, w));
            Ok(())
        });
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform4iv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Int32ArrayOrLongSequence,
    ) {
        self.uniform4iv(no_gc, location, val, 0, 0)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform4f(&self, location: Option<&WebGLUniformLocation>, x: f32, y: f32, z: f32, w: f32) {
        self.with_location(location, |location| {
            match location.type_() {
                constants::BOOL_VEC4 | constants::FLOAT_VEC4 => {},
                _ => return Err(InvalidOperation),
            }
            self.send_command(WebGLCommand::Uniform4f(location.id(), x, y, z, w));
            Ok(())
        });
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn Uniform4fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        val: Float32ArrayOrUnrestrictedFloatSequence,
    ) {
        self.uniform4fv(no_gc, location, val, 0, 0)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn UniformMatrix2fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        transpose: bool,
        val: Float32ArrayOrUnrestrictedFloatSequence,
    ) {
        self.uniform_matrix_2fv(no_gc, location, transpose, val, 0, 0)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn UniformMatrix3fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        transpose: bool,
        val: Float32ArrayOrUnrestrictedFloatSequence,
    ) {
        self.uniform_matrix_3fv(no_gc, location, transpose, val, 0, 0)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn UniformMatrix4fv(
        &self,
        no_gc: &NoGC,
        location: Option<&WebGLUniformLocation>,
        transpose: bool,
        val: Float32ArrayOrUnrestrictedFloatSequence,
    ) {
        self.uniform_matrix_4fv(no_gc, location, transpose, val, 0, 0)
    }

    // https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10
    fn GetUniform(
        &self,
        cx: &mut JSContext,
        program: &WebGLProgram,
        location: &WebGLUniformLocation,
        mut rval: MutableHandleValue,
    ) {
        if let Err(error) = self.uniform_check_program(program, location) {
            self.webgl_error(error);
            return rval.set(NullValue());
        }

        let triple = (self, program.id(), location.id());

        match location.type_() {
            constants::BOOL => rval.set(BooleanValue(uniform_get(
                triple,
                WebGLCommand::GetUniformBool,
            ))),
            constants::BOOL_VEC2 => {
                uniform_get(triple, WebGLCommand::GetUniformBool2).to_jsval(cx, rval)
            },
            constants::BOOL_VEC3 => {
                uniform_get(triple, WebGLCommand::GetUniformBool3).to_jsval(cx, rval)
            },
            constants::BOOL_VEC4 => {
                uniform_get(triple, WebGLCommand::GetUniformBool4).to_jsval(cx, rval)
            },
            constants::INT |
            constants::SAMPLER_2D |
            constants::SAMPLER_CUBE |
            WebGL2RenderingContextConstants::SAMPLER_2D_ARRAY |
            WebGL2RenderingContextConstants::SAMPLER_3D => {
                rval.set(Int32Value(uniform_get(triple, WebGLCommand::GetUniformInt)))
            },
            constants::INT_VEC2 => {
                uniform_typed::<Int32>(cx, &uniform_get(triple, WebGLCommand::GetUniformInt2), rval)
            },
            constants::INT_VEC3 => {
                uniform_typed::<Int32>(cx, &uniform_get(triple, WebGLCommand::GetUniformInt3), rval)
            },
            constants::INT_VEC4 => {
                uniform_typed::<Int32>(cx, &uniform_get(triple, WebGLCommand::GetUniformInt4), rval)
            },
            constants::FLOAT => rval
                .set(DoubleValue(
                    uniform_get(triple, WebGLCommand::GetUniformFloat) as f64,
                )),
            constants::FLOAT_VEC2 => uniform_typed::<Float32>(
                cx,
                &uniform_get(triple, WebGLCommand::GetUniformFloat2),
                rval,
            ),
            constants::FLOAT_VEC3 => uniform_typed::<Float32>(
                cx,
                &uniform_get(triple, WebGLCommand::GetUniformFloat3),
                rval,
            ),
            constants::FLOAT_VEC4 | constants::FLOAT_MAT2 => uniform_typed::<Float32>(
                cx,
                &uniform_get(triple, WebGLCommand::GetUniformFloat4),
                rval,
            ),
            constants::FLOAT_MAT3 => uniform_typed::<Float32>(
                cx,
                &uniform_get(triple, WebGLCommand::GetUniformFloat9),
                rval,
            ),
            constants::FLOAT_MAT4 => uniform_typed::<Float32>(
                cx,
                &uniform_get(triple, WebGLCommand::GetUniformFloat16),
                rval,
            ),
            _ => panic!("wrong uniform type"),
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn UseProgram(&self, program: Option<&WebGLProgram>) {
        if let Some(program) = program {
            if let Err(error) = self.validate_ownership(program) {
                return self.webgl_error(error);
            }
            if program.is_deleted() || !program.is_linked() {
                return self.webgl_error(InvalidOperation);
            }
            if program.is_in_use() {
                return;
            }
            program.in_use(true);
        }
        match self.current_program.get() {
            Some(ref current) if program != Some(&**current) => current.in_use(false),
            _ => {},
        }
        self.send_command(WebGLCommand::UseProgram(program.map(|p| p.id())));
        self.current_program.set(program);
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn ValidateProgram(&self, program: &WebGLProgram) {
        if let Err(error) = self.validate_ownership(program) {
            return self.webgl_error(error);
        }
        if let Err(e) = program.validate() {
            self.webgl_error(e);
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn VertexAttrib1f(&self, _cx: &mut JSContext, indx: u32, x: f32) {
        self.vertex_attrib(indx, x, 0f32, 0f32, 1f32)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn VertexAttrib1fv(
        &self,
        _cx: &mut JSContext,
        indx: u32,
        v: Float32ArrayOrUnrestrictedFloatSequence,
    ) {
        let values = match v {
            Float32ArrayOrUnrestrictedFloatSequence::Float32Array(v) => {
                v.to_vec().unwrap_or_default()
            },
            Float32ArrayOrUnrestrictedFloatSequence::UnrestrictedFloatSequence(v) => v,
        };
        if values.is_empty() {
            // https://github.com/KhronosGroup/WebGL/issues/2700
            return self.webgl_error(InvalidValue);
        }
        self.vertex_attrib(indx, values[0], 0f32, 0f32, 1f32);
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn VertexAttrib2f(&self, _cx: &mut JSContext, indx: u32, x: f32, y: f32) {
        self.vertex_attrib(indx, x, y, 0f32, 1f32)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn VertexAttrib2fv(
        &self,
        _cx: &mut JSContext,
        indx: u32,
        v: Float32ArrayOrUnrestrictedFloatSequence,
    ) {
        let values = match v {
            Float32ArrayOrUnrestrictedFloatSequence::Float32Array(v) => {
                v.to_vec().unwrap_or_default()
            },
            Float32ArrayOrUnrestrictedFloatSequence::UnrestrictedFloatSequence(v) => v,
        };
        if values.len() < 2 {
            // https://github.com/KhronosGroup/WebGL/issues/2700
            return self.webgl_error(InvalidValue);
        }
        self.vertex_attrib(indx, values[0], values[1], 0f32, 1f32);
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn VertexAttrib3f(&self, _cx: &mut JSContext, indx: u32, x: f32, y: f32, z: f32) {
        self.vertex_attrib(indx, x, y, z, 1f32)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn VertexAttrib3fv(
        &self,
        _cx: &mut JSContext,
        indx: u32,
        v: Float32ArrayOrUnrestrictedFloatSequence,
    ) {
        let values = match v {
            Float32ArrayOrUnrestrictedFloatSequence::Float32Array(v) => {
                v.to_vec().unwrap_or_default()
            },
            Float32ArrayOrUnrestrictedFloatSequence::UnrestrictedFloatSequence(v) => v,
        };
        if values.len() < 3 {
            // https://github.com/KhronosGroup/WebGL/issues/2700
            return self.webgl_error(InvalidValue);
        }
        self.vertex_attrib(indx, values[0], values[1], values[2], 1f32);
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn VertexAttrib4f(&self, _cx: &mut JSContext, indx: u32, x: f32, y: f32, z: f32, w: f32) {
        self.vertex_attrib(indx, x, y, z, w)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn VertexAttrib4fv(
        &self,
        _cx: &mut JSContext,
        indx: u32,
        v: Float32ArrayOrUnrestrictedFloatSequence,
    ) {
        let values = match v {
            Float32ArrayOrUnrestrictedFloatSequence::Float32Array(v) => {
                v.to_vec().unwrap_or_default()
            },
            Float32ArrayOrUnrestrictedFloatSequence::UnrestrictedFloatSequence(v) => v,
        };
        if values.len() < 4 {
            // https://github.com/KhronosGroup/WebGL/issues/2700
            return self.webgl_error(InvalidValue);
        }
        self.vertex_attrib(indx, values[0], values[1], values[2], values[3]);
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.10>
    fn VertexAttribPointer(
        &self,
        cx: &mut JSContext,
        index: u32,
        size: i32,
        type_: u32,
        normalized: bool,
        stride: i32,
        offset: i64,
    ) {
        let kind = VertexAttribPointerKind::Float { normalized };
        let res = match self.webgl_version() {
            WebGLVersion::WebGL1 => self
                .current_vao(cx)
                .vertex_attrib_pointer(index, size, type_, stride, offset, kind),
            WebGLVersion::WebGL2 => self
                .current_vao_webgl2(cx)
                .vertex_attrib_pointer(index, size, type_, stride, offset, kind),
        };
        if let Err(error) = res {
            self.webgl_error(error);
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.4>
    fn Viewport(&self, x: i32, y: i32, width: i32, height: i32) {
        if width < 0 || height < 0 {
            return self.webgl_error(InvalidValue);
        }

        self.send_command(WebGLCommand::SetViewport(x, y, width, height))
    }

    // https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8
    fn TexImage2D(
        &self,
        no_gc: &NoGC,
        target: u32,
        level: i32,
        internal_format: i32,
        width: i32,
        height: i32,
        border: i32,
        format: u32,
        data_type: u32,
        pixels: CustomAutoRooterGuard<Option<ArrayBufferView>>,
    ) -> ErrorResult {
        if !self.extension_manager.is_tex_type_enabled(data_type) {
            self.webgl_error(InvalidEnum);
            return Ok(());
        }

        let validator = TexImage2DValidator::new(
            self,
            target,
            level,
            internal_format as u32,
            width,
            height,
            border,
            format,
            data_type,
        );

        let TexImage2DValidatorResult {
            texture,
            target,
            width,
            height,
            level,
            border,
            internal_format,
            format,
            data_type,
        } = match validator.validate() {
            Ok(result) => result,
            Err(_) => return Ok(()), // NB: The validator sets the correct error for us.
        };

        if !internal_format.compatible_data_types().contains(&data_type) {
            return {
                self.webgl_error(InvalidOperation);
                Ok(())
            };
        }
        if texture.is_immutable() {
            return {
                self.webgl_error(InvalidOperation);
                Ok(())
            };
        }

        let unpacking_alignment = self.texture_unpacking_alignment.get();

        let expected_byte_length = match self.validate_tex_image_2d_data(
            width,
            height,
            format,
            data_type,
            unpacking_alignment,
            pixels.as_ref(),
        ) {
            Ok(byte_length) => byte_length,
            Err(()) => return Ok(()),
        };

        // If data is null, a buffer of sufficient size
        // initialized to 0 is passed.
        let buff = match *pixels {
            None => GenericSharedMemory::from_byte(0, expected_byte_length as usize),
            Some(ref data) => {
                let block = match self.unpack_block(
                    data.as_slice_safe(no_gc).unwrap_or_default(),
                    width,
                    height,
                    None,
                    bytes_per_pixel(format, data_type),
                ) {
                    Ok(block) => block,
                    Err(()) => return Ok(()),
                };
                GenericSharedMemory::from_bytes(&block)
            },
        };

        // From the WebGL spec:
        //
        //     "If pixels is non-null but its size is less than what
        //      is required by the specified width, height, format,
        //      type, and pixel storage parameters, generates an
        //      INVALID_OPERATION error."
        if buff.len() < expected_byte_length as usize {
            return {
                self.webgl_error(InvalidOperation);
                Ok(())
            };
        }

        let size = Size2D::new(width, height);

        if !self.validate_filterable_texture(
            &texture,
            target,
            level,
            internal_format,
            size,
            data_type,
        ) {
            // FIXME(nox): What is the spec for this? No error is emitted ever
            // by validate_filterable_texture.
            return Ok(());
        }

        let size = Size2D::new(width, height);

        let (alpha_treatment, y_axis_treatment) =
            self.get_current_unpack_state(Alpha::NotPremultiplied);

        self.tex_image_2d(
            &texture,
            target,
            data_type,
            internal_format,
            format,
            level,
            border,
            unpacking_alignment,
            size,
            TexSource::Pixels(TexPixels::from_array(
                buff,
                size,
                alpha_treatment,
                y_axis_treatment,
            )),
        );

        Ok(())
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8>
    fn TexImage2D_(
        &self,
        no_gc: &NoGC,
        target: u32,
        level: i32,
        internal_format: i32,
        format: u32,
        data_type: u32,
        source: TexImageSource,
    ) -> ErrorResult {
        if !self.extension_manager.is_tex_type_enabled(data_type) {
            self.webgl_error(InvalidEnum);
            return Ok(());
        }

        let pixels = match self.get_image_pixels(no_gc, source)? {
            Some(pixels) => pixels,
            None => return Ok(()),
        };

        let validator = TexImage2DValidator::new(
            self,
            target,
            level,
            internal_format as u32,
            pixels.size().width as i32,
            pixels.size().height as i32,
            0,
            format,
            data_type,
        );

        let TexImage2DValidatorResult {
            texture,
            target,
            level,
            border,
            internal_format,
            format,
            data_type,
            ..
        } = match validator.validate() {
            Ok(result) => result,
            Err(_) => return Ok(()), // NB: The validator sets the correct error for us.
        };

        if let Err(error) = self.validate_tex_image_source_format(internal_format, data_type) {
            self.webgl_error(error);
            return Ok(());
        }
        if !internal_format.compatible_data_types().contains(&data_type) {
            return {
                self.webgl_error(InvalidOperation);
                Ok(())
            };
        }
        if texture.is_immutable() {
            return {
                self.webgl_error(InvalidOperation);
                Ok(())
            };
        }

        if !self.validate_filterable_texture(
            &texture,
            target,
            level,
            internal_format,
            pixels.size(),
            data_type,
        ) {
            // FIXME(nox): What is the spec for this? No error is emitted ever
            // by validate_filterable_texture.
            return Ok(());
        }

        self.tex_image_2d(
            &texture,
            target,
            data_type,
            internal_format,
            format,
            level,
            border,
            1,
            pixels.size(),
            TexSource::Pixels(pixels),
        );
        Ok(())
    }

    // https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8
    fn TexSubImage2D(
        &self,
        no_gc: &NoGC,
        target: u32,
        level: i32,
        xoffset: i32,
        yoffset: i32,
        width: i32,
        height: i32,
        format: u32,
        data_type: u32,
        pixels: CustomAutoRooterGuard<Option<ArrayBufferView>>,
    ) -> ErrorResult {
        let validator = TexImage2DValidator::new_sub_image(
            self, target, level, width, height, format, data_type,
        );
        let TexImage2DValidatorResult {
            texture,
            target,
            width,
            height,
            level,
            format,
            data_type,
            ..
        } = match validator.validate() {
            Ok(result) => result,
            Err(_) => return Ok(()), // NB: The validator sets the correct error for us.
        };

        let unpacking_alignment = self.texture_unpacking_alignment.get();

        let expected_byte_length = match self.validate_tex_image_2d_data(
            width,
            height,
            format,
            data_type,
            unpacking_alignment,
            pixels.as_ref(),
        ) {
            Ok(byte_length) => byte_length,
            Err(()) => return Ok(()),
        };

        let Some(data) = pixels
            .as_ref()
            .map(|p| p.as_slice_safe(no_gc).unwrap_or(&[]))
        else {
            self.webgl_error(InvalidValue);
            return Ok(());
        };
        let block = match self.unpack_block(
            data,
            width,
            height,
            None,
            bytes_per_pixel(format, data_type),
        ) {
            Ok(block) => block,
            Err(()) => return Ok(()),
        };
        let buff = GenericSharedMemory::from_bytes(&block);

        // From the WebGL spec:
        //
        //     "If pixels is non-null but its size is less than what
        //      is required by the specified width, height, format,
        //      type, and pixel storage parameters, generates an
        //      INVALID_OPERATION error."
        if buff.len() < expected_byte_length as usize {
            return {
                self.webgl_error(InvalidOperation);
                Ok(())
            };
        }

        let (alpha_treatment, y_axis_treatment) =
            self.get_current_unpack_state(Alpha::NotPremultiplied);

        self.tex_sub_image_2d(
            texture,
            target,
            level,
            xoffset,
            yoffset,
            format,
            data_type,
            unpacking_alignment,
            TexPixels::from_array(
                buff,
                Size2D::new(width, height),
                alpha_treatment,
                y_axis_treatment,
            ),
        );
        Ok(())
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8>
    fn TexSubImage2D_(
        &self,
        no_gc: &NoGC,
        target: u32,
        level: i32,
        xoffset: i32,
        yoffset: i32,
        format: u32,
        data_type: u32,
        source: TexImageSource,
    ) -> ErrorResult {
        let Some(pixels) = self.get_image_pixels(no_gc, source)? else {
            return Ok(());
        };
        let validator = TexImage2DValidator::new_sub_image(
            self,
            target,
            level,
            pixels.size().width as i32,
            pixels.size().height as i32,
            format,
            data_type,
        );
        self.upload_tex_sub_image_2d(
            validator,
            Point2D::new(xoffset, yoffset),
            Point2D::zero(),
            pixels,
        );
        Ok(())
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8>
    fn TexParameterf(&self, target: u32, name: u32, value: f32) {
        self.tex_parameter(target, name, TexParameterValue::Float(value))
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.8>
    fn TexParameteri(&self, target: u32, name: u32, value: i32) {
        self.tex_parameter(target, name, TexParameterValue::Int(value))
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.6>
    fn CheckFramebufferStatus(&self, target: u32) -> u32 {
        // From the GLES 2.0.25 spec, 4.4 ("Framebuffer Objects"):
        //
        //    "If target is not FRAMEBUFFER, INVALID_ENUM is
        //     generated. If CheckFramebufferStatus generates an
        //     error, 0 is returned."
        if target != constants::FRAMEBUFFER {
            self.webgl_error(InvalidEnum);
            return 0;
        }

        match self.bound_draw_framebuffer.get() {
            Some(fb) => fb.check_status(),
            None => constants::FRAMEBUFFER_COMPLETE,
        }
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.7>
    fn RenderbufferStorage(&self, target: u32, internal_format: u32, width: i32, height: i32) {
        self.renderbuffer_storage(target, 0, internal_format, width, height)
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.6>
    fn FramebufferRenderbuffer(
        &self,
        target: u32,
        attachment: u32,
        renderbuffertarget: u32,
        rb: Option<&WebGLRenderbuffer>,
    ) {
        if let Some(rb) = rb &&
            let Err(error) = self.validate_ownership(rb)
        {
            return self.webgl_error(error);
        }

        if target != constants::FRAMEBUFFER || renderbuffertarget != constants::RENDERBUFFER {
            return self.webgl_error(InvalidEnum);
        }

        match self.bound_draw_framebuffer.get() {
            Some(fb) => {
                if let Err(error) = fb.renderbuffer(attachment, rb) {
                    self.webgl_error(error);
                }
            },
            None => self.webgl_error(InvalidOperation),
        };
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.6>
    fn FramebufferTexture2D(
        &self,
        target: u32,
        attachment: u32,
        textarget: u32,
        texture: Option<&WebGLTexture>,
        level: i32,
    ) {
        if let Some(texture) = texture &&
            let Err(error) = self.validate_ownership(texture)
        {
            return self.webgl_error(error);
        }

        if target != constants::FRAMEBUFFER {
            return self.webgl_error(InvalidEnum);
        }

        // From the GLES 2.0.25 spec, page 113:
        //
        //     "level specifies the mipmap level of the texture image
        //      to be attached to the framebuffer and must be
        //      0. Otherwise, INVALID_VALUE is generated."
        if level != 0 {
            return self.webgl_error(InvalidValue);
        }

        match self.bound_draw_framebuffer.get() {
            Some(fb) => {
                if let Err(error) = fb.texture2d(attachment, textarget, texture, level) {
                    self.webgl_error(error);
                }
            },
            None => self.webgl_error(InvalidOperation),
        };
    }

    /// <https://www.khronos.org/registry/webgl/specs/latest/1.0/#5.14.9>
    fn GetAttachedShaders(&self, program: &WebGLProgram) -> Option<Vec<DomRoot<WebGLShader>>> {
        if let Err(error) = self.validate_ownership(program) {
            self.webgl_error(error);
            return None;
        }
        match program.attached_shaders() {
            Ok(shaders) => Some(shaders),
            Err(error) => {
                self.webgl_error(error);
                None
            },
        }
    }

    /// <https://immersive-web.github.io/webxr/#dom-webglrenderingcontextbase-makexrcompatible>
    #[cfg(feature = "webxr")]
    fn MakeXRCompatible(&self, cx: &mut js::context::JSContext) -> RootedPromise {
        // XXXManishearth Fill in with compatibility checks when rust-webxr supports this
        Promise::new_resolved(cx, &self.global(), ())
    }
}

#[derive(Default, JSTraceable, MallocSizeOf)]
struct Capabilities {
    value: Cell<CapFlags>,
}

impl Capabilities {
    fn set(&self, cap: u32, set: bool) -> WebGLResult<bool> {
        let cap = CapFlags::from_enum(cap)?;
        let mut value = self.value.get();
        if value.contains(cap) == set {
            return Ok(false);
        }
        value.set(cap, set);
        self.value.set(value);
        Ok(true)
    }

    fn is_enabled(&self, cap: u32) -> WebGLResult<bool> {
        Ok(self.value.get().contains(CapFlags::from_enum(cap)?))
    }
}

impl Default for CapFlags {
    fn default() -> Self {
        CapFlags::DITHER
    }
}

macro_rules! capabilities {
    ($name:ident, $next:ident, $($rest:ident,)*) => {
        capabilities!($name, $next, $($rest,)* [$name = 1;]);
    };
    ($prev:ident, $name:ident, $($rest:ident,)* [$($tt:tt)*]) => {
        capabilities!($name, $($rest,)* [$($tt)* $name = Self::$prev.bits() << 1;]);
    };
    ($prev:ident, [$($name:ident = $value:expr;)*]) => {
        #[derive(Clone, Copy, JSTraceable, MallocSizeOf)]
        pub(crate) struct CapFlags(u16);

        bitflags! {
            impl CapFlags: u16 {
                $(const $name = $value;)*
            }
        }

        impl CapFlags {
            fn from_enum(cap: u32) -> WebGLResult<Self> {
                match cap {
                    $(constants::$name => Ok(Self::$name),)*
                    _ => Err(InvalidEnum),
                }
            }
        }
    };
}

capabilities! {
    BLEND,
    CULL_FACE,
    DEPTH_TEST,
    DITHER,
    POLYGON_OFFSET_FILL,
    SAMPLE_ALPHA_TO_COVERAGE,
    SAMPLE_COVERAGE,
    SCISSOR_TEST,
    STENCIL_TEST,
}

#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
#[derive(JSTraceable, MallocSizeOf)]
pub(crate) struct Textures {
    active_unit: Cell<u32>,
    units: Box<[TextureUnit]>,
}

impl Textures {
    fn new(max_combined_textures: u32) -> Self {
        Self {
            active_unit: Default::default(),
            units: (0..max_combined_textures)
                .map(|_| Default::default())
                .collect::<Vec<_>>()
                .into(),
        }
    }

    pub(crate) fn active_unit_enum(&self) -> u32 {
        self.active_unit.get() + constants::TEXTURE0
    }

    fn set_active_unit_enum(&self, index: u32) -> WebGLResult<()> {
        if (constants::TEXTURE0..constants::TEXTURE0 + self.units.len() as u32).contains(&index) {
            self.active_unit.set(index - constants::TEXTURE0);
            Ok(())
        } else {
            Err(InvalidEnum)
        }
    }

    pub(crate) fn active_texture_slot(
        &self,
        target: u32,
        webgl_version: WebGLVersion,
    ) -> WebGLResult<&MutNullableDom<WebGLTexture>> {
        let active_unit = self.active_unit();
        let is_webgl2 = webgl_version == WebGLVersion::WebGL2;
        match target {
            constants::TEXTURE_2D => Ok(&active_unit.tex_2d),
            constants::TEXTURE_CUBE_MAP => Ok(&active_unit.tex_cube_map),
            WebGL2RenderingContextConstants::TEXTURE_2D_ARRAY if is_webgl2 => {
                Ok(&active_unit.tex_2d_array)
            },
            WebGL2RenderingContextConstants::TEXTURE_3D if is_webgl2 => Ok(&active_unit.tex_3d),
            _ => Err(InvalidEnum),
        }
    }

    pub(crate) fn active_texture_for_image_target(
        &self,
        target: TexImageTarget,
    ) -> Option<DomRoot<WebGLTexture>> {
        let active_unit = self.active_unit();
        match target {
            TexImageTarget::Texture2D => active_unit.tex_2d.get(),
            TexImageTarget::Texture2DArray => active_unit.tex_2d_array.get(),
            TexImageTarget::Texture3D => active_unit.tex_3d.get(),
            TexImageTarget::CubeMap |
            TexImageTarget::CubeMapPositiveX |
            TexImageTarget::CubeMapNegativeX |
            TexImageTarget::CubeMapPositiveY |
            TexImageTarget::CubeMapNegativeY |
            TexImageTarget::CubeMapPositiveZ |
            TexImageTarget::CubeMapNegativeZ => active_unit.tex_cube_map.get(),
        }
    }

    fn active_unit(&self) -> &TextureUnit {
        &self.units[self.active_unit.get() as usize]
    }

    fn iter(&self) -> impl Iterator<Item = (u32, &TextureUnit)> {
        self.units
            .iter()
            .enumerate()
            .map(|(index, unit)| (index as u32 + constants::TEXTURE0, unit))
    }
}

#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
#[derive(Default, JSTraceable, MallocSizeOf)]
struct TextureUnit {
    tex_2d: MutNullableDom<WebGLTexture>,
    tex_cube_map: MutNullableDom<WebGLTexture>,
    tex_2d_array: MutNullableDom<WebGLTexture>,
    tex_3d: MutNullableDom<WebGLTexture>,
}

impl TextureUnit {
    fn unbind(&self, texture: &WebGLTexture) -> Option<u32> {
        let fields = [
            (&self.tex_2d, constants::TEXTURE_2D),
            (&self.tex_cube_map, constants::TEXTURE_CUBE_MAP),
            (
                &self.tex_2d_array,
                WebGL2RenderingContextConstants::TEXTURE_2D_ARRAY,
            ),
            (&self.tex_3d, WebGL2RenderingContextConstants::TEXTURE_3D),
        ];
        for &(slot, target) in &fields {
            if slot.get().is_some_and(|t| texture == &*t) {
                slot.set(None);
                return Some(target);
            }
        }
        None
    }
}

pub(crate) struct TexPixels {
    data: GenericSharedMemory,
    size: Size2D<u32>,
    pixel_format: Option<PixelFormat>,
    alpha_treatment: Option<AlphaTreatment>,
    y_axis_treatment: YAxisTreatment,
}

impl TexPixels {
    fn new(
        data: GenericSharedMemory,
        size: Size2D<u32>,
        pixel_format: PixelFormat,
        alpha_treatment: Option<AlphaTreatment>,
        y_axis_treatment: YAxisTreatment,
    ) -> Self {
        Self {
            data,
            size,
            pixel_format: Some(pixel_format),
            alpha_treatment,
            y_axis_treatment,
        }
    }

    pub(crate) fn from_array(
        data: GenericSharedMemory,
        size: Size2D<u32>,
        alpha_treatment: Option<AlphaTreatment>,
        y_axis_treatment: YAxisTreatment,
    ) -> Self {
        Self {
            data,
            size,
            pixel_format: None,
            alpha_treatment,
            y_axis_treatment,
        }
    }

    pub(crate) fn size(&self) -> Size2D<u32> {
        self.size
    }

    pub(crate) fn pixel_format(&self) -> Option<PixelFormat> {
        self.pixel_format
    }

    pub(crate) fn alpha_treatment(&self) -> Option<AlphaTreatment> {
        self.alpha_treatment
    }

    pub(crate) fn y_axis_treatment(&self) -> YAxisTreatment {
        self.y_axis_treatment
    }

    pub(crate) fn into_shared_memory(self) -> GenericSharedMemory {
        self.data
    }

    /// The `size` block at `origin`, or `None` if it does not fit. `origin` is counted in the
    /// image as uploaded, so from the bottom when the rows are flipped.
    pub(crate) fn sub_rect(self, origin: Point2D<u32>, size: Size2D<u32>) -> Option<Self> {
        if origin.x.checked_add(size.width)? > self.size.width ||
            origin.y.checked_add(size.height)? > self.size.height
        {
            return None;
        }
        if origin == Point2D::zero() && size == self.size {
            return Some(self);
        }
        let image_width = self.size.width as usize;
        let pixel_count = image_width * self.size.height as usize;
        let bytes_per_pixel = self.data.len().checked_div(pixel_count).unwrap_or_default();
        let top = match self.y_axis_treatment {
            YAxisTreatment::AsIs => origin.y,
            YAxisTreatment::Flipped => self.size.height - origin.y - size.height,
        } as usize;
        let row_bytes = size.width as usize * bytes_per_pixel;
        let mut block = Vec::with_capacity(row_bytes * size.height as usize);
        for row in top..top + size.height as usize {
            let start = (row * image_width + origin.x as usize) * bytes_per_pixel;
            block.extend_from_slice(&self.data[start..start + row_bytes]);
        }
        Some(Self {
            data: GenericSharedMemory::from_vec(block),
            size,
            ..self
        })
    }
}

pub(crate) enum TexSource {
    Pixels(TexPixels),
    BufferOffset(i64),
}

fn array_buffer_type_to_sized_type(type_: Type) -> Option<SizedDataType> {
    match type_ {
        Type::Uint8 | Type::Uint8Clamped => Some(SizedDataType::Uint8),
        Type::Uint16 => Some(SizedDataType::Uint16),
        Type::Uint32 => Some(SizedDataType::Uint32),
        Type::Int8 => Some(SizedDataType::Int8),
        Type::Int16 => Some(SizedDataType::Int16),
        Type::Int32 => Some(SizedDataType::Int32),
        Type::Float32 => Some(SizedDataType::Float32),
        Type::Float16 |
        Type::Float64 |
        Type::BigInt64 |
        Type::BigUint64 |
        Type::MaxTypedArrayViewType |
        Type::Int64 |
        Type::Simd128 => None,
    }
}

/// The bytes one pixel of `format` and `data_type` takes in client memory.
pub(crate) fn bytes_per_pixel(format: TexFormat, data_type: TexDataType) -> u32 {
    data_type.element_size() * format.components() / data_type.components_per_element()
}

/// Checks that `copyTexImage2D` may fill a texture of `destination` format from a color buffer
/// of `source` format (OpenGL ES 3.0.6 section 3.8.5); `InvalidOperation` otherwise. Returns the
/// type whose table 3.12 row is the new image's effective format, `None` for a sized destination.
fn validate_copy_tex_image_formats(
    source: TexFormat,
    destination: TexFormat,
) -> WebGLResult<Option<TexDataType>> {
    // Table 3.16: the texture may drop components but not add them; luminance reads red.
    let components = |format: TexFormat| -> Option<(u8, bool)> {
        Some(match format.to_unsized() {
            TexFormat::Alpha => (0b0001, false),
            TexFormat::Luminance | TexFormat::Red => (0b1000, false),
            TexFormat::LuminanceAlpha => (0b1001, false),
            TexFormat::RG => (0b1100, false),
            TexFormat::RGB => (0b1110, false),
            TexFormat::RGBA => (0b1111, false),
            TexFormat::RedInteger => (0b1000, true),
            TexFormat::RGInteger => (0b1100, true),
            TexFormat::RGBInteger => (0b1110, true),
            TexFormat::RGBAInteger => (0b1111, true),
            _ => return None,
        })
    };
    let (source_components, source_integer) = components(source).ok_or(InvalidOperation)?;
    let (destination_components, destination_integer) =
        components(destination).ok_or(InvalidOperation)?;
    if destination_components & !source_components != 0 ||
        source_integer != destination_integer ||
        source.is_srgb() != destination.is_srgb()
    {
        return Err(InvalidOperation);
    }
    let source_sizes = source.component_sizes().ok_or(InvalidOperation)?;
    // A sized destination must store its components exactly as the source does.
    if let Some(destination_sizes) = destination.component_sizes() {
        if destination.component_type() != source.component_type() ||
            destination_sizes
                .iter()
                .zip(source_sizes)
                .any(|(destination, source)| *destination != 0 && *destination != source)
        {
            return Err(InvalidOperation);
        }
        return Ok(None);
    }
    // An unsized destination uses the effective format with matching source sizes, if available;
    // otherwise, the closest larger sizes, falling back to the closest smaller ones. Float data stays float.
    let candidates: &[TexDataType] = match (source.component_type(), destination) {
        (Some(TexComponentType::Float), _) => &[TexDataType::HalfFloat, TexDataType::Float],
        (Some(TexComponentType::UnsignedNormalized), TexFormat::RGBA) => &[
            TexDataType::UnsignedByte,
            TexDataType::UnsignedShort4444,
            TexDataType::UnsignedShort5551,
        ],
        (Some(TexComponentType::UnsignedNormalized), TexFormat::RGB) => {
            &[TexDataType::UnsignedByte, TexDataType::UnsignedShort565]
        },
        (Some(TexComponentType::UnsignedNormalized), _) => {
            return Ok(Some(TexDataType::UnsignedByte));
        },
        _ => return Err(InvalidOperation),
    };
    let closest = |rule: fn(u8, u8) -> bool| {
        candidates
            .iter()
            .filter_map(|&data_type| {
                let sizes = destination
                    .effective_internal_format(data_type)
                    .component_sizes()
                    .expect("every candidate maps to a sized format");
                let distance = sizes
                    .iter()
                    .zip(source_sizes)
                    .filter(|(size, _)| **size != 0)
                    .map(|(size, source)| {
                        rule(*size, source).then_some(u32::from(size.abs_diff(source)))
                    })
                    .sum::<Option<u32>>()?;
                Some((distance, data_type))
            })
            .min_by_key(|(distance, _)| *distance)
            .map(|(_, data_type)| data_type)
    };
    closest(|size, source| size == source)
        .or_else(|| closest(|size, source| size >= source))
        .or_else(|| closest(|size, source| size <= source))
        .map(Some)
        .ok_or(InvalidOperation)
}
