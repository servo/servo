import asyncio

import pytest
import pytest_asyncio

from webdriver.bidi.modules.script import ContextTarget

pytestmark = pytest.mark.asyncio

NAVIGATION_STARTED_EVENT = "browsingContext.navigationStarted"
NAVIGATION_COMMITTED_EVENT = "browsingContext.navigationCommitted"
LOAD_EVENT = "browsingContext.load"
EVENTS = [NAVIGATION_STARTED_EVENT, NAVIGATION_COMMITTED_EVENT, LOAD_EVENT]


@pytest_asyncio.fixture
async def recorded_events(bidi_session, subscribe_events):
    """Record the navigation events in the order they arrive."""
    events = []
    remove_listeners = []

    async def on_event(method, data):
        events.append({"method": method, **data})

    for event_name in EVENTS:
        remove_listeners.append(bidi_session.add_event_listener(event_name, on_event))

    await subscribe_events(events=EVENTS)

    yield events

    for remove_listener in remove_listeners:
        remove_listener()


def events_of(events, context):
    return [event for event in events if event["context"] == context]


async def settle():
    # Long enough for an event that should not be emitted to arrive, and for a port that
    # loads about:blank into a new context to finish doing so.
    await asyncio.sleep(0.5)


@pytest.mark.parametrize("type_hint", ["tab", "window"])
async def test_navigate_right_after_create(bidi_session, recorded_events, inline, type_hint):
    new_context = await bidi_session.browsing_context.create(type_hint=type_hint)
    context = new_context["context"]

    try:
        url = inline("<div>foo</div>")
        result = await bidi_session.browsing_context.navigate(
            context=context, url=url, wait="complete"
        )
        await settle()

        # Only the navigation of the command is reported, whatever brought about:blank into the context.
        events = events_of(recorded_events, context)
        assert [event["method"] for event in events] == EVENTS
        for event in events:
            assert event["navigation"] == result["navigation"]
            assert event["url"] == url
    finally:
        await bidi_session.browsing_context.close(context=context)


@pytest.mark.parametrize("type_hint", ["tab", "window"])
async def test_navigate_to_about_blank_after_create(bidi_session, recorded_events, type_hint):
    new_context = await bidi_session.browsing_context.create(type_hint=type_hint)
    context = new_context["context"]

    try:
        await settle()
        assert events_of(recorded_events, context) == []

        result = await bidi_session.browsing_context.navigate(
            context=context, url="about:blank", wait="complete"
        )
        await settle()

        # A navigation to about:blank that a command asked for is reported like any other.
        events = events_of(recorded_events, context)
        assert [event["method"] for event in events] == EVENTS
        for event in events:
            assert event["navigation"] == result["navigation"]
            assert event["url"] == "about:blank"
    finally:
        await bidi_session.browsing_context.close(context=context)


@pytest.mark.parametrize("type_hint", ["tab", "window"])
async def test_reload_after_create(bidi_session, recorded_events, type_hint):
    new_context = await bidi_session.browsing_context.create(type_hint=type_hint)
    context = new_context["context"]

    try:
        await settle()
        assert events_of(recorded_events, context) == []

        result = await bidi_session.browsing_context.reload(context=context, wait="complete")
        await settle()

        # The reload of a context that was never navigated loads about:blank, and that load is reported.
        events = events_of(recorded_events, context)
        assert [event["method"] for event in events] == EVENTS
        for event in events:
            assert event["navigation"] == result["navigation"]
            assert event["url"] == "about:blank"
    finally:
        await bidi_session.browsing_context.close(context=context)


@pytest.mark.parametrize("type_hint", ["tab", "window"])
async def test_new_context_navigates_itself_to_about_blank(
    bidi_session, recorded_events, wait_for_bidi_events, type_hint
):
    new_context = await bidi_session.browsing_context.create(type_hint=type_hint)
    context = new_context["context"]

    try:
        await settle()
        assert events_of(recorded_events, context) == []

        await bidi_session.script.evaluate(
            # The navigation unloads the document, so it starts after the command has returned.
            expression="""setTimeout(() => { location.href = "about:blank"; }, 0);""",
            target=ContextTarget(context),
            await_promise=False,
        )
        await wait_for_bidi_events(recorded_events, len(EVENTS))
        await settle()

        # A navigation that the document of a new context starts is not part of creating the context.
        events = events_of(recorded_events, context)
        assert [event["method"] for event in events] == EVENTS
        assert events[0]["navigation"] is not None
        for event in events:
            assert event["navigation"] == events[0]["navigation"]
            assert event["url"] == "about:blank"
    finally:
        await bidi_session.browsing_context.close(context=context)
