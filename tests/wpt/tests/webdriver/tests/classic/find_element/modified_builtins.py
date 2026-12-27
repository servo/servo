import pytest

from tests.support.classic.asserts import assert_success


# The page's changes to built-ins last until it goes away, and a later test can use the same window without navigating it.
@pytest.fixture(autouse=True)
def navigate_away_after_test(session):
    yield
    session.url = "about:blank"


def find_element(session, using, value):
    return session.transport.send(
        "POST", "session/{session_id}/element".format(**vars(session)),
        {"using": using, "value": value})


# Changes that pages make to built-ins, for example with polyfills, which mustn't change how elements are found.
@pytest.mark.parametrize("modification", [
    "delete Promise.prototype.finally",
    "delete window.Promise",
    "delete JSON.stringify",
    "Array.prototype[Symbol.iterator] = function* () {}",
    "Array.prototype.toJSON = () => 'page'",
])
def test_modified_by_page(session, inline, modification):
    session.url = inline(f"<script>{modification}</script><p>foo</p>")

    response = find_element(session, "css selector", "p")
    assert_success(response)
