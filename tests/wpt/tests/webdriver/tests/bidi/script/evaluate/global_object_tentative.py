import pytest
from webdriver.bidi.modules.script import ContextTarget, SerializationOptions

pytestmark = pytest.mark.asyncio

# Tentative: the spec doesn't say whether a remote end can add properties to the global object. Page script can find and
# change any property there, including one with a symbol as its name, so this expects none.

PAGE = """
<div id="host"></div><p>paragraph</p>
<script>
    document.getElementById("host").attachShadow({ mode: "closed" }).innerHTML = "<span>in shadow tree</span>";
    window.keysAtLoad = Reflect.ownKeys(window);
</script>
"""


async def test_script_commands_add_no_global_properties(bidi_session, top_context, inline, subscribe_events, wait_for_event, wait_for_future_safe):
    await bidi_session.browsing_context.navigate(context=top_context["context"], url=inline(PAGE), wait="complete")
    target = ContextTarget(top_context["context"])

    # Commands that make the remote end keep something for the page: shared ids for nodes, handles, and channels.
    host = await bidi_session.script.evaluate(
        expression="document.getElementById('host')", target=target, await_promise=False,
        serialization_options=SerializationOptions(max_dom_depth=None, include_shadow_tree="all"))
    await bidi_session.script.evaluate(expression="({ a: 1 })", target=target, await_promise=False, result_ownership="root")
    await bidi_session.script.call_function(
        function_declaration="(node) => node", arguments=[{"sharedId": host["sharedId"]}], target=target, await_promise=False)
    await bidi_session.browsing_context.locate_nodes(context=top_context["context"], locator={"type": "css", "value": "p"})
    await subscribe_events(events=["script.message"])
    on_message = wait_for_event("script.message")
    await bidi_session.script.call_function(
        function_declaration="(send) => send(document.querySelector('p'))",
        arguments=[{"type": "channel", "value": {"channel": "global-object"}}], target=target, await_promise=False)
    await wait_for_future_safe(on_message)

    result = await bidi_session.script.evaluate(
        expression="Reflect.ownKeys(window).filter(key => key !== 'keysAtLoad' && !window.keysAtLoad.includes(key)).map(String)",
        target=target, await_promise=False)
    assert result == {"type": "array", "value": []}
