import pytest
import pytest_asyncio
from webdriver.bidi.modules.script import ContextTarget, SerializationOptions

from ... import any_string, recursive_compare

pytestmark = pytest.mark.asyncio


# The page's changes to built-ins and DOM methods last until it goes away, and a later test can use the same browsing
# context without navigating it.
@pytest_asyncio.fixture(autouse=True)
async def navigate_away_after_test(bidi_session, top_context):
    yield
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url="about:blank", wait="complete"
    )


# Tentative: the spec's node serialization reads nodeType, nodeValue, localName and namespaceURI with Get(),
# which runs getters that page script defined, so it doesn't yet forbid what this test checks. Browsers read
# these properties natively, so that page script can't get hold of a closed shadow root while a node is
# serialized. See https://github.com/w3c/webdriver-bidi/issues/1240.

# Replaces DOM getters and methods, and the Map methods, with versions that record any closed shadow root,
# or node inside one, that they are called with.
OVERRIDE_SCRIPT = """
    window.receivedClosedShadowTreeNodes = [];
    const getRootNode = Node.prototype.getRootNode;
    const record = (name, value) => {
        if (value instanceof Node && getRootNode.call(value) instanceof ShadowRoot)
            window.receivedClosedShadowTreeNodes.push(name);
    };

    for (const [prototype, names] of [
        [Node.prototype, ["childNodes", "nodeType", "nodeValue", "ownerDocument", "localName", "namespaceURI"]],
        [Element.prototype, ["attributes", "localName", "namespaceURI"]],
    ]) {
        for (const name of names) {
            const descriptor = Object.getOwnPropertyDescriptor(prototype, name);
            if (!descriptor)
                continue;
            // The rest of the descriptor stays, such as a setter, so that only reading the property changes.
            Object.defineProperty(prototype, name, {
                ...descriptor,
                get() {
                    record(name, this);
                    return descriptor.get.call(this);
                },
            });
        }
    }

    Node.prototype.getRootNode = function(options) {
        record("getRootNode", this);
        return getRootNode.call(this, options);
    };

    for (const name of ["get", "has", "set", "delete"]) {
        const method = Map.prototype[name];
        Map.prototype[name] = function(key, ...rest) {
            record(`Map.prototype.${name}`, key);
            return method.call(this, key, ...rest);
        };
    }
"""


async def test_closed_shadow_root_not_exposed_to_page_overrides(
    bidi_session, get_test_page, top_context
):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"],
        url=get_test_page(shadow_root_mode="closed"),
        wait="complete",
    )

    await bidi_session.script.evaluate(
        expression=OVERRIDE_SCRIPT,
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )

    result = await bidi_session.script.evaluate(
        expression="""document.querySelector("#custom-element")""",
        target=ContextTarget(top_context["context"]),
        await_promise=False,
        serialization_options=SerializationOptions(
            max_dom_depth=None, include_shadow_tree="all"
        ),
    )

    recursive_compare({
        "type": "node",
        "sharedId": any_string,
        "value": {
            "localName": "custom-element",
            "nodeType": 1,
            "shadowRoot": {
                "type": "node",
                "sharedId": any_string,
                "value": {
                    "mode": "closed",
                    "nodeType": 11,
                },
            },
        },
    }, result)

    # Another command, which can look at the nodes that the previous one serialized.
    received = await bidi_session.script.evaluate(
        expression="window.receivedClosedShadowTreeNodes",
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )

    assert received == {"type": "array", "value": []}


# Defines accessors on Object.prototype and replaces Array.prototype.push, and records whether any object they
# see holds the closed shadow tree's contents: the id of the element inside it, which is only in its attributes.
ACCESSOR_OVERRIDE_SCRIPT = """
    window.receivedClosedShadowTreeData = [];
    const keys = Object.keys;
    const push = Array.prototype.push;
    const holdsClosedShadowTreeData = (value, seen = new Set) => {
        if (typeof value === "string")
            return value.includes("in-shadow-dom");
        if (!value || typeof value !== "object" || seen.has(value))
            return false;
        seen.add(value);
        for (const key of keys(value)) {
            const descriptor = Object.getOwnPropertyDescriptor(value, key);
            if (descriptor && "value" in descriptor && holdsClosedShadowTreeData(descriptor.value, seen))
                return true;
        }
        return false;
    };
    const record = (name, ...values) => {
        if (values.some(value => holdsClosedShadowTreeData(value)))
            push.call(window.receivedClosedShadowTreeData, name);
    };

    for (const name of ["toJSON", "then"]) {
        Object.defineProperty(Object.prototype, name, {
            __proto__: null,
            get() {
                record(name, this);
                return undefined;
            },
            configurable: true,
        });
    }

    for (const name of ["value", "internalId", "children", "shadowRoot", "sharedId", "attributes"]) {
        // Descriptors without a prototype, since the "value" setter would otherwise make every descriptor have a value.
        Object.defineProperty(Object.prototype, name, {
            __proto__: null,
            set(value) {
                record(name, this, value);
                Object.defineProperty(this, name, { __proto__: null, value, writable: true, enumerable: true, configurable: true });
            },
            configurable: true,
        });
    }

    Array.prototype.push = function(...items) {
        record("Array.prototype.push", this, items);
        return push.apply(this, items);
    };
"""


@pytest.mark.parametrize("expression", [
    """document.querySelector("#custom-element")""",
    """[document.querySelector("#custom-element")]""",
    """new Map([["host", document.querySelector("#custom-element")]])""",
    """({ host: document.querySelector("#custom-element") })""",
], ids=["node", "array", "map", "object"])
async def test_closed_shadow_tree_not_exposed_to_page_accessors(
    bidi_session, get_test_page, top_context, expression
):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"],
        url=get_test_page(shadow_root_mode="closed"),
        wait="complete",
    )

    await bidi_session.script.evaluate(
        expression=ACCESSOR_OVERRIDE_SCRIPT,
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )

    await bidi_session.script.evaluate(
        expression=expression,
        target=ContextTarget(top_context["context"]),
        await_promise=True,
        serialization_options=SerializationOptions(
            max_dom_depth=None, include_shadow_tree="all"
        ),
    )

    received = await bidi_session.script.evaluate(
        expression="window.receivedClosedShadowTreeData",
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )

    assert received == {"type": "array", "value": []}


async def test_closed_shadow_root_not_exposed_to_overrides_from_page_load(
    bidi_session, inline, top_context
):
    # The page replaces the Map methods before the session first uses it.
    url = inline(f"""
        <script>{OVERRIDE_SCRIPT}</script>
        <div id="host"></div>
        <script>
            document.getElementById("host").attachShadow({{ mode: "closed" }}).innerHTML = `<div id="in-shadow-dom"></div>`;
        </script>
    """)
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=url, wait="complete"
    )

    await bidi_session.script.evaluate(
        expression="""document.getElementById("host")""",
        target=ContextTarget(top_context["context"]),
        await_promise=False,
        serialization_options=SerializationOptions(
            max_dom_depth=None, include_shadow_tree="all"
        ),
    )

    received = await bidi_session.script.evaluate(
        expression="window.receivedClosedShadowTreeNodes",
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )

    assert received == {"type": "array", "value": []}
