/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

unsafe extern "C" {
    fn run_c_api_tests() -> i32;
    fn run_c_integration_tests() -> i32;
    fn run_c_refresh_driver_tests() -> i32;
    fn run_c_input_tests() -> i32;
    fn run_c_custom_scheme_tests() -> i32;
    fn run_c_javascript_tests() -> i32;
}

pub fn c_api_tests() {
    let result = unsafe { run_c_api_tests() };
    assert_eq!(result, 0, "C API tests failed");
}

pub fn c_integration_tests() {
    let result = unsafe { run_c_integration_tests() };
    assert_eq!(result, 0, "C integration tests failed");
}

pub fn c_refresh_driver_tests() {
    let result = unsafe { run_c_refresh_driver_tests() };
    assert_eq!(result, 0, "C refresh driver tests failed");
}

pub fn c_input_tests() {
    let result = unsafe { run_c_input_tests() };
    assert_eq!(result, 0, "C input tests failed");
}

pub fn c_custom_scheme_tests() {
    let result = unsafe { run_c_custom_scheme_tests() };
    assert_eq!(result, 0, "C custom scheme tests failed");
}

pub fn c_javascript_tests() {
    let result = unsafe { run_c_javascript_tests() };
    assert_eq!(result, 0, "C JavaScript tests failed");
}
