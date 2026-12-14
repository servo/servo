/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use script::test::webgl::{GlType, HALF_FLOAT, HALF_FLOAT_OES, WebGLVersion, effective_type};
use style::thread_state::{self, ThreadState};

#[test]
fn webgl2_half_float_upload_on_gles_with_oes_texture_half_float() {
    thread_state::initialize(ThreadState::SCRIPT);
    let type_ = effective_type(
        WebGLVersion::WebGL2,
        GlType::Gles,
        "GL_OES_texture_half_float",
        HALF_FLOAT_OES,
    );
    assert_eq!(type_, HALF_FLOAT);
}
