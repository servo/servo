/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

unsafe extern "C" {
    pub fn run_c_api_tests() -> i32;
    pub fn run_c_integration_tests() -> i32;
    pub fn run_c_refresh_driver_tests() -> i32;
    pub fn run_c_input_tests() -> i32;
    pub fn run_c_custom_scheme_tests() -> i32;
    pub fn run_c_javascript_tests() -> i32;
    pub fn run_c_up_to_date_frame_tests() -> i32;
}

pub fn c_api_test(test_fn: unsafe extern "C" fn() -> i32) {
    let result = unsafe { test_fn() };
    assert_eq!(result, 0, "C test failed");
}
