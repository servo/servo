import pytest
import pytest_asyncio
from webdriver.bidi.modules.script import ContextTarget

pytestmark = pytest.mark.asyncio


# The page's changes to built-ins and DOM methods last until it goes away, and a later test can use the same browsing
# context without navigating it.
@pytest_asyncio.fixture(autouse=True)
async def navigate_away_after_test(bidi_session, top_context):
    yield
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url="about:blank", wait="complete"
    )


# Tentative: the spec deserializes a map, a set and an object with Map(), Set() and Object.fromEntries(), which call
# Map.prototype.set() and Set.prototype.add(), and iterate their argument with Array.prototype[Symbol.iterator]. So
# changes to these that page script made before the call change the arguments that the function receives. See
# https://github.com/w3c/webdriver-bidi/issues/1240.

# Changes that pages make to built-ins, for example with polyfills.
MODIFICATIONS = [
    "Array.prototype[Symbol.iterator] = function* () {}",
    "Map.prototype.set = function () {}",
    "Set.prototype.add = function () {}",
]

ARGUMENTS = [
    {"type": "object", "value": [["a", {"type": "string", "value": "b"}]]},
    {"type": "array", "value": [{"type": "string", "value": "c"}]},
    {"type": "map", "value": [["d", {"type": "number", "value": 2}]]},
    {"type": "set", "value": [{"type": "number", "value": 3}]},
]


@pytest.mark.parametrize("modification", MODIFICATIONS)
async def test_arguments_with_modified_builtins(bidi_session, top_context, inline, modification):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=inline(f"<script>{modification}</script>"), wait="complete"
    )

    result = await bidi_session.script.call_function(
        function_declaration="(...args) => args",
        arguments=ARGUMENTS,
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )
    assert result == {"type": "array", "value": ARGUMENTS}
