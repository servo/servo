import pytest
from webdriver.bidi.modules.script import ContextTarget

pytestmark = pytest.mark.asyncio


# Serializing a console method's arguments needs stack, and can fail near the stack limit. That mustn't affect later
# commands.
async def test_console_near_stack_limit(bidi_session, subscribe_events, top_context, inline):
    await subscribe_events(events=["log.entryAdded"])

    # Each level that catches the stack overflow logs, so some level logs with almost no stack left.
    url = inline(
        """
        <script>
            function recurse() {
                try {
                    recurse();
                } catch {
                    console.log({});
                }
            }
            recurse();
        </script>
        """
    )
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=url, wait="complete"
    )

    result = await bidi_session.script.evaluate(
        expression="({ foo: 'bar' })",
        await_promise=False,
        target=ContextTarget(top_context["context"]),
    )
    assert result == {"type": "object", "value": [["foo", {"type": "string", "value": "bar"}]]}
