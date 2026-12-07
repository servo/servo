import pytest
from webdriver.bidi.modules.script import ContextTarget

pytestmark = pytest.mark.asyncio


# Serializing a console method's arguments can run page script, which can remove the frame whose console method was
# called.
async def test_getter_removes_frame(
    bidi_session, subscribe_events, top_context, test_page_same_origin_frame
):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=test_page_same_origin_frame, wait="complete"
    )
    await subscribe_events(events=["log.entryAdded"])

    await bidi_session.script.evaluate(
        expression="""
            const iframe = document.querySelector("iframe");
            iframe.contentWindow.console.log({
                get foo() {
                    iframe.remove();
                    return "bar";
                }
            });
        """,
        await_promise=False,
        target=ContextTarget(top_context["context"]),
    )

    result = await bidi_session.script.evaluate(
        expression="document.querySelectorAll('iframe').length",
        await_promise=False,
        target=ContextTarget(top_context["context"]),
    )
    assert result == {"type": "number", "value": 0}
