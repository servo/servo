import asyncio

import pytest
import pytest_asyncio

from webdriver.bidi.modules.script import ContextTarget

pytestmark = pytest.mark.asyncio

DOM_CONTENT_LOADED_EVENT = "browsingContext.domContentLoaded"
LOAD_EVENT = "browsingContext.load"

REOPEN_DOCUMENT = """document.open(); document.write("<h1>Replaced</h1>"); document.close();"""


@pytest_asyncio.fixture
async def recorded_events(bidi_session, subscribe_events):
    """Record the domContentLoaded and load events in the order they arrive."""
    events = []
    remove_listeners = []

    async def on_event(method, data):
        events.append({"method": method, **data})

    for event_name in [DOM_CONTENT_LOADED_EVENT, LOAD_EVENT]:
        remove_listeners.append(bidi_session.add_event_listener(event_name, on_event))

    await subscribe_events(events=[DOM_CONTENT_LOADED_EVENT, LOAD_EVENT])

    yield events

    for remove_listener in remove_listeners:
        remove_listener()


def events_of(events, context, method=None):
    return [
        event for event in events
        if event["context"] == context and (method is None or event["method"] == method)
    ]


async def settle():
    # Long enough for an event that should not be emitted, or that some ports emit for
    # the about:blank they load into a new context, to arrive.
    await asyncio.sleep(0.5)


async def reopen_document(bidi_session, context):
    await bidi_session.script.evaluate(
        expression=REOPEN_DOCUMENT,
        target=ContextTarget(context),
        await_promise=True,
    )
    await settle()


async def test_navigated_document_reopened_twice(
    bidi_session, recorded_events, inline, new_tab
):
    context = new_tab["context"]
    result = await bidi_session.browsing_context.navigate(
        context=context, url=inline("<div>foo</div>"), wait="complete"
    )
    await settle()

    # Both events of a reopened document have the id of the navigation that created the document.
    for _ in range(2):
        recorded_events.clear()
        await reopen_document(bidi_session, context)

        events = events_of(recorded_events, context)
        assert [event["method"] for event in events] == [DOM_CONTENT_LOADED_EVENT, LOAD_EVENT]
        for event in events:
            assert event["navigation"] == result["navigation"]


@pytest.mark.parametrize("type_hint", ["tab", "window"])
async def test_new_context_reopened(bidi_session, recorded_events, type_hint):
    new_context = await bidi_session.browsing_context.create(type_hint=type_hint)
    context = new_context["context"]

    try:
        await settle()
        recorded_events.clear()
        await reopen_document(bidi_session, context)

        # Whether or not a navigation created the document of a new context, both events
        # have a navigation id, and it is the same one.
        events = events_of(recorded_events, context)
        assert [event["method"] for event in events] == [DOM_CONTENT_LOADED_EVENT, LOAD_EVENT]
        assert events[0]["navigation"] is not None
        assert events[0]["navigation"] == events[1]["navigation"]
    finally:
        await bidi_session.browsing_context.close(context=context)


async def test_window_open_reopened(bidi_session, recorded_events, top_context):
    known_contexts = {
        info["context"] for info in await bidi_session.browsing_context.get_tree(max_depth=0)
    }
    await bidi_session.script.evaluate(
        expression="""window.open('');""",
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )
    await settle()

    opened = [
        info["context"]
        for info in await bidi_session.browsing_context.get_tree(max_depth=0)
        if info["context"] not in known_contexts
    ]
    assert len(opened) == 1
    context = opened[0]

    try:
        # The initial about:blank document of the opened window is not a navigation.
        assert events_of(recorded_events, context) == []

        await reopen_document(bidi_session, context)

        events = events_of(recorded_events, context)
        assert [event["method"] for event in events] == [DOM_CONTENT_LOADED_EVENT, LOAD_EVENT]
        assert events[0]["navigation"]
        assert events[0]["navigation"] == events[1]["navigation"]
    finally:
        await bidi_session.browsing_context.close(context=context)


async def test_reopened_while_subresource_is_loading(
    bidi_session, recorded_events, inline, url, new_tab
):
    context = new_tab["context"]
    await settle()
    recorded_events.clear()

    slow_image = url(
        "/webdriver/tests/bidi/browsing_context/support/empty.svg", query="pipe=trickle(d1)"
    )
    # The document reopens itself before the load of the frame has finished.
    page = inline(f"""
        <img src="{slow_image}">
        <script>
            setTimeout(() => {{
                document.open();
                document.write("<h1>Replaced</h1>");
                document.close();
            }}, 0);
        </script>
    """)

    result = await bidi_session.browsing_context.navigate(
        context=context, url=page, wait="complete"
    )
    await settle()

    # The load is reported once, although the reopened document fires a load event of its own.
    load_events = events_of(recorded_events, context, LOAD_EVENT)
    assert len(load_events) == 1
    assert load_events[0]["navigation"] == result["navigation"]


async def test_iframe_reopened_from_parent(
    bidi_session, recorded_events, test_page_same_origin_frame, new_tab
):
    context = new_tab["context"]
    await bidi_session.browsing_context.navigate(
        context=context, url=test_page_same_origin_frame, wait="complete"
    )
    await settle()

    contexts = await bidi_session.browsing_context.get_tree(root=context)
    child_context = contexts[0]["children"][0]["context"]
    child_load_events = events_of(recorded_events, child_context, LOAD_EVENT)
    assert len(child_load_events) == 1
    child_navigation = child_load_events[0]["navigation"]
    recorded_events.clear()

    await bidi_session.script.evaluate(
        expression="""
            const childDocument = frames[0].document;
            childDocument.open();
            childDocument.write("<h1>Replaced</h1>");
            childDocument.close();
        """,
        target=ContextTarget(context),
        await_promise=True,
    )
    await settle()

    # Only the iframe is reported, and once.
    assert events_of(recorded_events, context) == []
    load_events = events_of(recorded_events, child_context, LOAD_EVENT)
    assert len(load_events) == 1
    assert load_events[0]["navigation"] == child_navigation


async def test_reopened_after_navigation_that_did_not_commit(
    bidi_session, recorded_events, inline, url, new_tab
):
    context = new_tab["context"]
    slow_image = url(
        "/webdriver/tests/bidi/browsing_context/support/empty.svg", query="pipe=trickle(d2)"
    )
    await bidi_session.browsing_context.navigate(
        context=context, url=inline(f"""<img src="{slow_image}">"""), wait="interactive"
    )

    # A navigation that never commits replaces the load of the page, which was still in progress.
    no_content_url = url("/webdriver/tests/support/http_handlers/status.py?status=204")
    await bidi_session.script.evaluate(
        expression=f"""location.href = "{no_content_url}";""",
        target=ContextTarget(context),
        await_promise=False,
    )
    await asyncio.sleep(1)

    recorded_events.clear()
    await reopen_document(bidi_session, context)

    assert len(events_of(recorded_events, context, LOAD_EVENT)) == 1
