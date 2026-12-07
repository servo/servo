// META: title=XMLHttpRequest: upload listeners only force a CORS-preflight request for asynchronous requests with a body
// META: script=/common/get-host-info.sub.js
// META: script=/common/utils.js

// https://xhr.spec.whatwg.org/#the-send()-method
// https://fetch.spec.whatwg.org/#cors-preflight-fetch

"use strict";

const uploadEventTypes =
    ["loadstart", "progress", "abort", "error", "load", "timeout", "loadend"];

function createURLs() {
  const url = new URL("/xhr/resources/cors-upload-listener-timing.py",
                      get_host_info().HTTP_REMOTE_ORIGIN);
  url.searchParams.set("id", token());
  url.searchParams.set("cors", "allow");
  const reportURL = new URL(url);
  reportURL.searchParams.set("read", "1");
  return { url, reportURL };
}

async function getRequestMethods(reportURL) {
  const response = await fetch(reportURL);
  assert_true(response.ok, "Request log is readable");
  return response.json();
}

function addUploadListeners(xhr) {
  const uploadEvents = [];
  for (const type of uploadEventTypes) {
    xhr.upload.addEventListener(type, e => uploadEvents.push(e.type));
  }
  return uploadEvents;
}

function testAsync(method, body, expectedMethods, description) {
  promise_test(async t => {
    const { url, reportURL } = createURLs();
    const xhr = new XMLHttpRequest();
    t.add_cleanup(() => xhr.abort());
    xhr.open(method, url);
    const uploadEvents = addUploadListeners(xhr);
    const loadend = new Promise(resolve => {
      xhr.addEventListener("loadend", resolve, { once: true });
    });
    xhr.send(body);
    await loadend;

    assert_equals(xhr.status, 200, "status");
    if (body === null || method === "GET") {
      assert_array_equals(uploadEvents, [], "No upload events without a body");
    }
    assert_array_equals(await getRequestMethods(reportURL), expectedMethods,
                        "Requests received by the server");
  }, description);
}

testAsync("POST", "test", ["OPTIONS", "POST"],
          "Asynchronous POST with a body and upload listeners forces a CORS-preflight request");
testAsync("POST", "", ["OPTIONS", "POST"],
          "Asynchronous POST with an empty body and upload listeners forces a CORS-preflight request");
testAsync("POST", null, ["POST"],
          "Asynchronous POST without a body and upload listeners does not force a CORS-preflight request");
testAsync("GET", null, ["GET"],
          "Asynchronous GET with upload listeners does not force a CORS-preflight request");
testAsync("GET", "test", ["GET"],
          "Asynchronous GET with an ignored body and upload listeners does not force a CORS-preflight request");

promise_test(async () => {
  const { url, reportURL } = createURLs();
  const xhr = new XMLHttpRequest();
  xhr.open("POST", url, false);
  const uploadEvents = addUploadListeners(xhr);
  xhr.send("test");

  assert_equals(xhr.status, 200, "status");
  assert_equals(xhr.responseText, "test", "responseText");
  assert_array_equals(uploadEvents, [], "No upload events for synchronous requests");
  assert_array_equals(await getRequestMethods(reportURL), ["POST"],
                      "Requests received by the server");
}, "Synchronous POST with a body and upload listeners does not force a CORS-preflight request");
