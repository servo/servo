/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#[test]
fn c_custom_scheme_tests() {
    servo_capi_tests::c_api_test(servo_capi_tests::run_c_custom_scheme_tests);
}
