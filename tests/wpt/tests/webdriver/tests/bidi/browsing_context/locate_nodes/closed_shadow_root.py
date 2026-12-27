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


# The spec locates nodes with the algorithms of selectors and innerText, not through the DOM methods and getters that page
# script can replace. Those would receive the start node, here a closed shadow root, and the nodes in its tree. XPath
# isn't tested: a shadow root, like any document fragment, isn't a valid context node for an XPath expression.
OVERRIDE_SCRIPT = """
    window.receivedClosedShadowTreeNodes = [];
    const getRootNode = Node.prototype.getRootNode;
    const push = Array.prototype.push;
    const record = (name, ...values) => {
        for (const value of values) {
            if (value instanceof Node && getRootNode.call(value) instanceof ShadowRoot)
                push.call(window.receivedClosedShadowTreeNodes, name);
        }
    };

    for (const [prototype, names] of [
        [Node.prototype, ["childNodes", "firstChild", "nodeType", "textContent"]],
        [Element.prototype, ["children", "localName", "namespaceURI"]],
        [DocumentFragment.prototype, ["children"]],
        [HTMLElement.prototype, ["innerText"]],
    ]) {
        for (const name of names) {
            const descriptor = Object.getOwnPropertyDescriptor(prototype, name);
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

    for (const [prototype, name] of [
        [Node.prototype, "getRootNode"],
        [Element.prototype, "querySelectorAll"],
        [DocumentFragment.prototype, "querySelectorAll"],
        [Document.prototype, "evaluate"],
    ]) {
        const method = prototype[name];
        prototype[name] = function(...args) {
            record(name, this, ...args);
            return method.apply(this, args);
        };
    }
"""

EXPECTED_DIV = {
    "type": "node",
    "sharedId": any_string,
    "value": {"localName": "div", "attributes": {"id": "in-shadow-dom"}},
}


@pytest.mark.parametrize("locator,expected", [
    ({"type": "css", "value": "#in-shadow-dom"}, [EXPECTED_DIV]),
    ({"type": "innerText", "value": "text in shadow tree"}, [EXPECTED_DIV]),
], ids=["css", "innerText"])
async def test_closed_shadow_root_start_node_not_exposed_to_page_overrides(
    bidi_session, get_test_page, top_context, locator, expected
):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"],
        url=get_test_page(
            shadow_root_mode="closed",
            shadow_doc="""<div id="in-shadow-dom">text in shadow tree</div>""",
        ),
        wait="complete",
    )

    host = await bidi_session.script.evaluate(
        expression="""document.querySelector("custom-element")""",
        target=ContextTarget(top_context["context"]),
        await_promise=False,
        serialization_options=SerializationOptions(include_shadow_tree="all"),
    )
    shadow_root_id = host["value"]["shadowRoot"]["sharedId"]

    await bidi_session.script.evaluate(
        expression=OVERRIDE_SCRIPT,
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )

    nodes = await bidi_session.browsing_context.locate_nodes(
        context=top_context["context"],
        locator=locator,
        start_nodes=[{"sharedId": shadow_root_id}],
    )
    recursive_compare(expected, nodes)

    received = await bidi_session.script.evaluate(
        expression="window.receivedClosedShadowTreeNodes",
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )
    assert received == {"type": "array", "value": []}
