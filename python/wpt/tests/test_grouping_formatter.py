# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

from wpt.grouping_formatter import ServoHandler


def test_no_tests_have_run_by_default():
    handler = ServoHandler()

    assert not handler.has_run_tests


def test_test_end_marks_a_test_as_run():
    handler = ServoHandler()
    handler.running_tests["0"] = "/example.html"

    handler.test_end(
        {
            "thread": "0",
            "test": "/example.html",
            "subsuite": "",
            "status": "PASS",
            "expected": "PASS",
            "time": 0,
        }
    )

    assert handler.has_run_tests
    assert handler.completed_tests == 1
