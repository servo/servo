import pytest

from tests.support.classic.asserts import assert_success
from . import execute_script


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
        [Set.prototype, "add"], [Set.prototype, "has"], [Set.prototype, "forEach"],
        [Map.prototype, "get"], [Map.prototype, "set"], [Map.prototype, "has"], [Map.prototype, "delete"], [Map.prototype, "forEach"],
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


@pytest.mark.parametrize("modification", MODIFICATIONS)
def test_modified_by_page(session, inline, modification):
    session.url = inline(f"<script>{modification}</script>")

    response = execute_script(session, "return [1, {a: 'b'}]")
    assert_success(response, [1, {"a": "b"}])


@pytest.mark.parametrize("modification", MODIFICATIONS)
def test_modified_by_script(session, inline, modification):
    session.url = inline("<p>")

    response = execute_script(session, f"{modification}; return [1, {{a: 'b'}}]")
    assert_success(response, [1, {"a": "b"}])


def test_replacements_not_called(session, inline):
    session.url = inline(f"<p><script>{REPLACEMENTS_SCRIPT}</script>")

    response = execute_script(session, "return [1, {a: 'b'}, document.querySelector('p')]")
    assert response.status == 200

    response = execute_script(session, "return window.calledReplacements")
    assert_success(response, [])
