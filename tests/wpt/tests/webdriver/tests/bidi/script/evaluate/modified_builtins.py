import pytest
import pytest_asyncio
from webdriver.bidi.modules.script import ContextTarget, SerializationOptions

pytestmark = pytest.mark.asyncio


# The page's changes to built-ins and DOM methods last until it goes away, and a later test can use the same browsing
# context without navigating it.
@pytest_asyncio.fixture(autouse=True)
async def navigate_away_after_test(bidi_session, top_context):
    yield
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url="about:blank", wait="complete"
    )


# Changes that pages make to built-ins, for example with polyfills, which mustn't change how scripts run or how their
# results are serialized.
MODIFICATIONS = [
    "delete Promise.prototype.finally",
    "delete Promise.race",
    "Promise.race = () => { throw Symbol(); }",
    "delete window.Promise",
    "Promise.prototype.then = function () { throw new Error('page'); }",
    "delete JSON.stringify",
    "Array.prototype[Symbol.iterator] = function* () {}",
    "Array.prototype.toJSON = () => 'page'",
]

EXPECTED_RESULT = {
    "type": "array",
    "value": [
        {"type": "number", "value": 1},
        {"type": "object", "value": [["a", {"type": "string", "value": "b"}]]},
        {"type": "date", "value": "1970-01-01T00:00:00.000Z"},
    ],
}


# Replaces built-ins and DOM methods that a remote end could use with functions that record whether they're called.
# Page script that runs while a command does could read its internals, for example through Function.prototype.caller.
REPLACEMENTS_SCRIPT = """
    window.calledReplacements = [];
    const apply = Reflect.apply;
    const construct = Reflect.construct;
    const defineProperties = Object.defineProperties;
    const getOwnPropertyDescriptors = Object.getOwnPropertyDescriptors;
    const push = Array.prototype.push;
    const record = name => apply(push, window.calledReplacements, [name]);
    const replacements = [
        [window, "Set"], [window, "Map"], [window, "Promise"], [window, "setTimeout"], [window, "clearTimeout"],
        [Set.prototype, "add"], [Set.prototype, "has"], [Set.prototype, "forEach"], [Set.prototype, "values"],
        [Map.prototype, "get"], [Map.prototype, "set"], [Map.prototype, "has"], [Map.prototype, "delete"], [Map.prototype, "forEach"],
        [Map.prototype, "entries"],
        [Promise, "race"], [Promise, "resolve"], [Promise, "reject"], [Promise.prototype, "then"], [Promise.prototype, "finally"],
        [Reflect, "apply"], [Object, "keys"], [Object, "defineProperty"], [Object, "setPrototypeOf"], [Object, "fromEntries"],
        [JSON, "parse"], [JSON, "stringify"], [Array.prototype, "map"], [Array.prototype, "forEach"],
        [String.prototype, "split"], [String.prototype, "startsWith"], [Node.prototype, "getRootNode"],
    ];
    const replaced = [];
    for (const [object, name] of replacements) {
        const original = object[name];
        // Not strict, so that a replacement could see its caller through Function.prototype.caller.
        const replacement = function () {
            record(name);
            return new.target ? construct(original, arguments, new.target === replacement ? original : new.target) : apply(original, this, arguments);
        };
        object[name] = replacement;
        apply(push, replaced, [[replacement, original]]);
    }
    // A replaced constructor keeps its prototype and static methods, including replaced ones, so that it works as before.
    for (const [replacement, original] of replaced)
        defineProperties(replacement, getOwnPropertyDescriptors(original));
"""


@pytest.mark.parametrize("await_promise", [False, True])
@pytest.mark.parametrize("modification", MODIFICATIONS)
async def test_modified_by_page(bidi_session, top_context, inline, modification, await_promise):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=inline(f"<script>{modification}</script>"), wait="complete"
    )

    value = "[1, {a: 'b'}, new Date(0)]"
    result = await bidi_session.script.evaluate(
        expression=f"(async () => {value})()" if await_promise else value,
        target=ContextTarget(top_context["context"]),
        await_promise=await_promise,
    )
    assert result == EXPECTED_RESULT


@pytest.mark.parametrize("await_promise", [False, True])
@pytest.mark.parametrize("modification", MODIFICATIONS)
async def test_modified_by_script(bidi_session, top_context, inline, modification, await_promise):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=inline("<p>"), wait="complete"
    )

    result = await bidi_session.script.evaluate(
        expression=f"""({"async " if await_promise else ""}() => {{
            {modification};
            return [1, {{a: 'b'}}, new Date(0)];
        }})()""",
        target=ContextTarget(top_context["context"]),
        await_promise=await_promise,
    )
    assert result == EXPECTED_RESULT


@pytest.mark.parametrize("await_promise", [False, True])
async def test_replacements_not_called(bidi_session, top_context, inline, await_promise):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"],
        url=inline(f"<p><script>window.collections = [new Map([[1, 2]]), new Set([3])]; {REPLACEMENTS_SCRIPT}</script>"),
        wait="complete",
    )

    # The script itself only uses what wasn't replaced.
    value = "[1, {a: 'b'}, new Date(0), window.collections, document.querySelector('p')]"
    await bidi_session.script.evaluate(
        expression=f"(async () => {value})()" if await_promise else value,
        target=ContextTarget(top_context["context"]),
        await_promise=await_promise,
        serialization_options=SerializationOptions(max_dom_depth=None),
    )

    result = await bidi_session.script.evaluate(
        expression="window.calledReplacements",
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )
    assert result == {"type": "array", "value": []}
