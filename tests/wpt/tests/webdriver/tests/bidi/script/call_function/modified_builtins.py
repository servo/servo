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


# Changes that pages make to built-ins, for example with polyfills, which mustn't change how arguments are
# deserialized, how functions are called, or how their results are serialized.
MODIFICATIONS = [
    "delete Promise.prototype.finally",
    "Promise.race = () => { throw Symbol(); }",
    "delete window.Promise",
    "Promise.prototype.then = function () { throw new Error('page'); }",
    "delete JSON.parse",
    "Array.prototype.toJSON = () => 'page'",
    "delete window.Map",
    "delete window.Date",
    "delete window.BigInt",
    "delete window.RegExp",
]

# Changes that the spec's deserialization of arguments observes, which mustn't change how results are serialized.
MODIFICATIONS_AFTER_DESERIALIZATION = [
    "Array.prototype[Symbol.iterator] = function* () {}",
    "Map.prototype.set = function () {}",
    "Set.prototype.add = function () {}",
]

ARGUMENTS = [
    {"type": "number", "value": 1},
    {"type": "object", "value": [["a", {"type": "string", "value": "b"}]]},
    {"type": "array", "value": [{"type": "string", "value": "c"}]},
    {"type": "map", "value": [["d", {"type": "number", "value": 2}]]},
    {"type": "set", "value": [{"type": "number", "value": 3}]},
    {"type": "date", "value": "1970-01-01T00:00:00.000Z"},
    {"type": "bigint", "value": "4"},
    {"type": "regexp", "value": {"pattern": "a", "flags": "g"}},
]


@pytest.mark.parametrize("await_promise", [False, True])
@pytest.mark.parametrize("modification", MODIFICATIONS)
async def test_modified_by_page(bidi_session, top_context, inline, modification, await_promise):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=inline(f"<script>{modification}</script>"), wait="complete"
    )

    result = await bidi_session.script.call_function(
        function_declaration=f"{'async ' if await_promise else ''}(...args) => args",
        arguments=ARGUMENTS,
        target=ContextTarget(top_context["context"]),
        await_promise=await_promise,
    )
    assert result == {"type": "array", "value": ARGUMENTS}


@pytest.mark.parametrize("await_promise", [False, True])
@pytest.mark.parametrize("modification", MODIFICATIONS + MODIFICATIONS_AFTER_DESERIALIZATION)
async def test_modified_by_function(bidi_session, top_context, inline, modification, await_promise):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=inline("<p>"), wait="complete"
    )

    result = await bidi_session.script.call_function(
        function_declaration=f"""{"async " if await_promise else ""}(...args) => {{
            {modification};
            return args;
        }}""",
        arguments=ARGUMENTS,
        target=ContextTarget(top_context["context"]),
        await_promise=await_promise,
    )
    assert result == {"type": "array", "value": ARGUMENTS}
