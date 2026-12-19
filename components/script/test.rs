/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

// For compile-fail tests only.
// pub use script_bindings::cell::DomRefCell;
// pub use crate::dom::bindings::root::Dom;
pub use crate::dom::bindings::str::{ByteString, DOMString};
// pub use crate::dom::node::Node;

pub mod area {
    pub use crate::dom::html::htmlareaelement::{Area, Shape};
}

#[expect(non_snake_case)]
pub mod size_of {
    use std::mem::size_of;

    use crate::dom::characterdata::CharacterData;
    use crate::dom::element::Element;
    use crate::dom::element::storage::ContentAttributeData;
    use crate::dom::eventtarget::EventTarget;
    use crate::dom::html::htmldivelement::HTMLDivElement;
    use crate::dom::html::htmlelement::HTMLElement;
    use crate::dom::html::htmlimageelement::HTMLImageElement;
    use crate::dom::html::htmlscriptelement::HTMLScriptElement;
    use crate::dom::html::htmlspanelement::HTMLSpanElement;
    use crate::dom::html::htmlvideoelement::HTMLVideoElement;
    use crate::dom::node::Node;
    use crate::dom::text::Text;

    pub fn CharacterData() -> usize {
        size_of::<CharacterData>()
    }

    pub fn Element() -> usize {
        size_of::<Element>()
    }

    pub fn EventTarget() -> usize {
        size_of::<EventTarget>()
    }

    pub fn HTMLDivElement() -> usize {
        size_of::<HTMLDivElement>()
    }

    pub fn HTMLElement() -> usize {
        size_of::<HTMLElement>()
    }

    pub fn HTMLImageElement() -> usize {
        size_of::<HTMLImageElement>()
    }

    pub fn HTMLScriptElement() -> usize {
        size_of::<HTMLScriptElement>()
    }

    pub fn HTMLSpanElement() -> usize {
        size_of::<HTMLSpanElement>()
    }

    pub fn HTMLVideoElement() -> usize {
        size_of::<HTMLVideoElement>()
    }

    pub fn Node() -> usize {
        size_of::<Node>()
    }

    pub fn Text() -> usize {
        size_of::<Text>()
    }

    pub fn ContentAttributeData() -> usize {
        size_of::<ContentAttributeData>()
    }
}

pub mod srcset {
    pub use crate::dom::srcset::{Descriptor, ImageSource, parse_a_srcset_attribute};
}

pub mod timeranges {
    pub use crate::dom::timeranges::TimeRangesContainer;
}

pub mod text_input {
    pub use embedder_traits::EditingDirection;

    pub use crate::dom::html::form_controls::text_input::{
        ClipboardProvider, Lines, SelectionDirection, TextInput,
    };
}

pub mod encoding_detection {
    pub use crate::dom::servoparser::encoding::{
        get_xml_encoding, prescan_the_byte_stream_to_determine_the_encoding,
    };
}

pub mod unminify {
    pub use crate::dom::html::htmlscriptelement::substitute_with_local_script;
    pub use crate::unminify::create_output_file_in_directory;
}

pub mod console {
    pub use crate::dom::console::{ConsoleTable, TableRow};
}

#[cfg(feature = "webgl")]
pub mod webgl {
    pub use glow::{HALF_FLOAT, HALF_FLOAT_OES};
    pub use servo_canvas_traits::webgl::{GlType, TexFormat, WebGLVersion};
    use servo_canvas_traits::webgl::{NativeGLVersion, WebGLSLVersion};

    use crate::dom::webgl::extensions::oestexturehalffloat::OESTextureHalfFloat;
    use crate::dom::webgl::extensions::{WebGLExtension, WebGLExtensions};

    /// Returns the data type an upload of `type_` sends to a GL context listing `gl_extensions`.
    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub fn effective_type(
        webgl_version: WebGLVersion,
        api_type: GlType,
        gl_extensions: &str,
        type_: u32,
    ) -> u32 {
        // Upload types do not depend on the GLSL or native GL version.
        let glsl_version = WebGLSLVersion { major: 0, minor: 0 };
        let gl_version = NativeGLVersion { major: 0, minor: 0 };
        let extensions = WebGLExtensions::new(webgl_version, api_type, glsl_version, gl_version);
        extensions.init_once(|| gl_extensions.to_owned());
        extensions.effective_type(type_)
    }

    /// Returns the internal format used when uploading `internal_format` with `type_` to a GL
    /// context with the extensions listed in `gl_extensions` and OES_texture_half_float enabled.
    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub fn effective_half_float_internal_format(
        webgl_version: WebGLVersion,
        api_type: GlType,
        gl_extensions: &str,
        internal_format: TexFormat,
        type_: u32,
    ) -> TexFormat {
        // Upload types do not depend on the GLSL or native GL version.
        let glsl_version = WebGLSLVersion { major: 0, minor: 0 };
        let gl_version = NativeGLVersion { major: 0, minor: 0 };
        let extensions = WebGLExtensions::new(webgl_version, api_type, glsl_version, gl_version);
        extensions.init_once(|| gl_extensions.to_owned());
        OESTextureHalfFloat::enable(&extensions);
        extensions.get_effective_tex_internal_format(internal_format, type_)
    }
}
