import pytest

from tests.support.classic.asserts import assert_success
from . import execute_async_script


# The page's changes to built-ins last until it goes away, and a later test can use the same window without navigating it.
@pytest.fixture(autouse=True)
def navigate_away_after_test(session):
    yield
    session.url = "about:blank"


# Changes that pages make to built-ins, for example with polyfills, which mustn't change how scripts run or how their
# results are serialized.
MODIFICATIONS = [
    "delete Promise.prototype.finally",
    "delete Promise.race",
    "Promise.race = () => { throw Symbol(); }",
    "delete window.Promise",
    "delete JSON.stringify",
    "Array.prototype[Symbol.iterator] = function* () {}",
    "Array.prototype.toJSON = () => 'page'",
]


@pytest.mark.parametrize("modification", MODIFICATIONS)
def test_modified_by_page(session, inline, modification):
    session.url = inline(f"<script>{modification}</script>")

    response = execute_async_script(session, "arguments[0]([1, {a: 'b'}])")
    assert_success(response, [1, {"a": "b"}])


@pytest.mark.parametrize("modification", MODIFICATIONS)
def test_modified_by_script(session, inline, modification):
    session.url = inline("<p>")

    response = execute_async_script(session, f"""
        let resolve = arguments[0];
        {modification};
        resolve([1, {{a: 'b'}}]);
        """)
    assert_success(response, [1, {"a": "b"}])
