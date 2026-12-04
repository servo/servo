/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! WebGL integration tests.
mod common;

use std::rc::Rc;

use servo::{JSValue, WebViewBuilder};
use servo_config::prefs::Preferences;
use url::Url;

use crate::common::{ServoTest, WebViewDelegateImpl, evaluate_javascript};

/// Builds many VAOs. Every other one is made the way three.js does it, with the
/// attribute and index buffers created before the VAO that points at them; the
/// rest create the VAO first. The GC finalizes objects in an order the test
/// cannot control, so mixing both makes it likelier that some buffer is
/// finalized before the VAO that still points at it. Half of the VAOs become
/// garbage straight away and are collected by `TestUtils.gc()`. The other half
/// stay reachable until the script thread shuts down and runs its final GC.
const CREATE_SCENES: &str = r#"
(() => {
  function vaoApi(gl) {
    if (gl instanceof WebGL2RenderingContext) {
      return {
        create: () => gl.createVertexArray(),
        bind: vao => gl.bindVertexArray(vao),
      };
    }
    const ext = gl.getExtension("OES_vertex_array_object");
    return ext && {
      create: () => ext.createVertexArrayOES(),
      bind: vao => ext.bindVertexArrayOES(vao),
    };
  }

  function newBuffer(gl, target, bytes) {
    const buffer = gl.createBuffer();
    gl.bindBuffer(target, buffer);
    gl.bufferData(target, new Uint8Array(bytes), gl.STATIC_DRAW);
    return buffer;
  }

  function populate(gl, api, count) {
    const meshes = [];
    for (let i = 0; i < count; i++) {
      const vaoFirst = i % 2 == 1;
      const earlyVao = vaoFirst ? api.create() : null;
      const positions = newBuffer(gl, gl.ARRAY_BUFFER, 36);
      const normals = newBuffer(gl, gl.ARRAY_BUFFER, 36);
      gl.bindBuffer(gl.ARRAY_BUFFER, null);

      const vao = earlyVao || api.create();
      api.bind(vao);
      gl.bindBuffer(gl.ARRAY_BUFFER, positions);
      gl.enableVertexAttribArray(0);
      gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
      gl.bindBuffer(gl.ARRAY_BUFFER, normals);
      gl.enableVertexAttribArray(1);
      gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 0, 0);
      // Bound while the VAO is bound, so the VAO holds the index buffer.
      newBuffer(gl, gl.ELEMENT_ARRAY_BUFFER, 12);
      api.bind(null);
      gl.bindBuffer(gl.ARRAY_BUFFER, null);

      meshes.push(vao);
    }
    return meshes;
  }

  // Reports "ok" or the reason each context type could not be used.
  const status = {};
  window.liveScenes = [];
  for (const type of ["webgl2", "webgl"]) {
    const canvas = document.createElement("canvas");
    let creationError = "no webglcontextcreationerror event";
    canvas.addEventListener("webglcontextcreationerror", event => {
      creationError = `webglcontextcreationerror: ${event.statusMessage}`;
    });
    const gl = canvas.getContext(type);
    if (!gl) {
      status[type] = `getContext returned null (${creationError})`;
      continue;
    }
    const api = vaoApi(gl);
    if (!api) {
      status[type] = "OES_vertex_array_object is not supported";
      continue;
    }
    populate(gl, api, 64);
    window.liveScenes.push({ gl, meshes: populate(gl, api, 64) });
    status[type] = "ok";
  }
  TestUtils.gc();
  return status;
})()
"#;

/// A VAO and the buffers it points at can be finalized in the same GC, in any
/// order. This happens mid-page, and always at shutdown when the script
/// thread runs its final GC. With the default `hard_fail` option, a panic in
/// the script thread aborts this test process.
#[test]
fn test_vertex_array_objects_and_buffers_collected_together() {
    assert!(
        cfg!(feature = "webgl"),
        "Build this test with the `webgl` feature, or getContext() always returns null",
    );

    let servo_test = ServoTest::new_with_builder(|builder| {
        let mut preferences = Preferences::default();
        preferences.network_http_proxy_uri = String::new();
        preferences.network_https_proxy_uri = String::new();
        preferences.dom_webgl2_enabled = true;
        preferences.dom_testutils_enabled = true;
        builder.preferences(preferences)
    });

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .url(Url::parse("data:text/html,<!DOCTYPE html>").unwrap())
        .delegate(delegate.clone())
        .build();

    let result = evaluate_javascript(&servo_test, webview.clone(), CREATE_SCENES);
    let Ok(JSValue::Object(status)) = &result else {
        panic!("Setting up the WebGL scenes failed: {result:?}");
    };
    eprintln!("WebGL setup: {status:?}");
    // three.js uses WebGL 2, so that is the case that must run. WebGL 1 shares
    // the same VertexArrayObject code and is only exercised when available.
    assert_eq!(
        status.get("webgl2"),
        Some(&JSValue::String("ok".into())),
        "WebGL 2 is needed to reproduce the three.js case",
    );

    // The page must still answer after the mid-page collection.
    assert_eq!(
        evaluate_javascript(&servo_test, webview.clone(), "true"),
        Ok(JSValue::Boolean(true)),
    );
    assert_eq!(
        delegate.crashes.get(),
        0,
        "The page should not have crashed"
    );

    // Same order as the reported embedder: the WebView goes first, then Servo,
    // whose shutdown runs the script thread's final GC.
    drop(webview);
    drop(servo_test);
}

/// Uses a WebGL 1 `OES_vertex_array_object` VAO from creation to deletion and
/// returns `{status: "ok" | "unsupported" | "failed", step, detail}`. Every step
/// checks `gl.getError()` as well as its own condition, but it is the
/// `createVertexArrayOES()` null check that catches
/// <https://github.com/servo/servo/issues/50104>: see the comment there.
const EXERCISE_WEBGL1_VAO: &str = r#"
(() => {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 4;
  const gl = canvas.getContext("webgl");
  if (!gl) {
    return { status: "failed", step: "getContext", detail: "getContext(\"webgl\") returned null" };
  }
  const ext = gl.getExtension("OES_vertex_array_object");
  if (!ext) {
    return { status: "unsupported" };
  }

  // Ends a step: fails it if GL reported an error or `condition` is false.
  let step;
  function expect(name, condition = true) {
    step = name;
    const error = gl.getError();
    if (error !== gl.NO_ERROR) {
      throw `GL error 0x${error.toString(16)}`;
    }
    if (!condition) {
      throw "check failed";
    }
  }

  function newBuffer(target, data) {
    const buffer = gl.createBuffer();
    gl.bindBuffer(target, buffer);
    gl.bufferData(target, data, gl.STATIC_DRAW);
    return buffer;
  }

  function vaoState() {
    return [
      gl.getParameter(ext.VERTEX_ARRAY_BINDING_OES),
      gl.getParameter(gl.ELEMENT_ARRAY_BUFFER_BINDING),
      gl.getVertexAttrib(0, gl.VERTEX_ATTRIB_ARRAY_ENABLED),
      gl.getVertexAttrib(0, gl.VERTEX_ATTRIB_ARRAY_BUFFER_BINDING),
    ];
  }
  const same = (a, b) => a.every((value, i) => value === b[i]);

  try {
    // Keep this null check: it is what catches servo/servo#50104. When the GL
    // call fails, the WebGL thread reads the GL error itself and only logs it,
    // so getError() still returns NO_ERROR and only the null VAO shows it.
    const vao = ext.createVertexArrayOES();
    expect("createVertexArrayOES() returns a VAO", vao !== null);
    ext.bindVertexArrayOES(vao);
    expect("bindVertexArrayOES", ext.isVertexArrayOES(vao));

    // A triangle that covers the whole canvas, recorded in the VAO.
    const positions = newBuffer(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]));
    const indices = newBuffer(gl.ELEMENT_ARRAY_BUFFER, new Uint16Array([0, 1, 2]));
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
    expect("record vertex state", same(vaoState(), [vao, indices, true, positions]));

    ext.bindVertexArrayOES(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
    expect("bind default VAO", same(vaoState(), [null, null, false, null]));
    ext.bindVertexArrayOES(vao);
    expect("rebind VAO", same(vaoState(), [vao, indices, true, positions]));

    const program = gl.createProgram();
    for (const [type, source] of [
      [gl.VERTEX_SHADER, "attribute vec2 p; void main() { gl_Position = vec4(p, 0.0, 1.0); }"],
      [gl.FRAGMENT_SHADER, "void main() { gl_FragColor = vec4(0.0, 1.0, 0.0, 1.0); }"],
    ]) {
      const shader = gl.createShader(type);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      gl.attachShader(program, shader);
    }
    gl.bindAttribLocation(program, 0, "p");
    gl.linkProgram(program);
    gl.useProgram(program);
    expect("link program", gl.getProgramParameter(program, gl.LINK_STATUS));

    gl.drawElements(gl.TRIANGLES, 3, gl.UNSIGNED_SHORT, 0);
    const pixel = new Uint8Array(4);
    gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
    expect(`draw (read back [${pixel}])`, pixel.join() === "0,255,0,255");

    ext.bindVertexArrayOES(null);
    ext.deleteVertexArrayOES(vao);
    expect("deleteVertexArrayOES", !ext.isVertexArrayOES(vao));
    return { status: "ok" };
  } catch (error) {
    return { status: "failed", step: String(step), detail: String(error) };
  }
})()
"#;

/// Regression test for WebGL 1 `OES_vertex_array_object` on macOS Legacy GL 2.1
/// contexts, where core 3.x VAO entry points (`glGenVertexArrays`, etc.) fail
/// with `GL_INVALID_OPERATION` and the `*APPLE` entry points must be used
/// instead: <https://github.com/servo/servo/issues/50104>. Without that, the
/// page sees `createVertexArrayOES()` return null.
#[test]
fn test_webgl1_oes_vertex_array_object() {
    assert!(
        cfg!(feature = "webgl"),
        "Build this test with the `webgl` feature, or getContext() always returns null",
    );

    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .url(Url::parse("data:text/html,<!DOCTYPE html>").unwrap())
        .delegate(delegate.clone())
        .build();

    let result = evaluate_javascript(&servo_test, webview.clone(), EXERCISE_WEBGL1_VAO);
    let Ok(JSValue::Object(report)) = &result else {
        panic!("Evaluating WebGL 1 OES_vertex_array_object test failed: {result:?}");
    };
    let field = |name: &str| match report.get(name) {
        Some(JSValue::String(value)) => value.as_str(),
        _ => "",
    };
    match field("status") {
        "ok" => {},
        "unsupported" => {
            assert!(
                !cfg!(target_os = "macos"),
                "OES_vertex_array_object must be supported on macOS",
            );
            eprintln!("Skipping: OES_vertex_array_object is not supported");
        },
        _ => panic!(
            "WebGL 1 OES_vertex_array_object failed at step `{}`: {}",
            field("step"),
            field("detail"),
        ),
    }

    assert_eq!(
        delegate.crashes.get(),
        0,
        "The page should not have crashed"
    );

    drop(webview);
    drop(servo_test);
}
