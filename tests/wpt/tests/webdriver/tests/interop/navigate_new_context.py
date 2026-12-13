import asyncio

import pytest

pytestmark = pytest.mark.asyncio

NAVIGATION_STARTED_EVENT = "browsingContext.navigationStarted"
NAVIGATION_COMMITTED_EVENT = "browsingContext.navigationCommitted"
LOAD_EVENT = "browsingContext.load"
EVENTS = [NAVIGATION_STARTED_EVENT, NAVIGATION_COMMITTED_EVENT, LOAD_EVENT]


@pytest.mark.capabilities({"pageLoadStrategy": "none"})
async def test_navigate_to_about_blank_in_new_context(
    bidi_session, current_session, subscribe_events, wait_for_bidi_events
):
    events = []
    remove_listeners = []

    async def on_event(method, data):
        events.append({"method": method, **data})

    for event_name in EVENTS:
        remove_listeners.append(bidi_session.add_event_listener(event_name, on_event))
    await subscribe_events(events=EVENTS)

    original_handle = current_session.window_handle
    new_context = await bidi_session.browsing_context.create(type_hint="tab")
    context = new_context["context"]

    try:
        # Long enough for a port that loads about:blank into a new context to finish doing so.
        await asyncio.sleep(0.5)
        assert [event for event in events if event["context"] == context] == []

        # With the page load strategy "none" the command returns without waiting for the navigation.
        current_session.window_handle = context
        events.clear()
        current_session.url = "about:blank"
        await wait_for_bidi_events(events, len(EVENTS))
        await asyncio.sleep(0.5)

        # A navigation to about:blank that a classic command asked for is reported like any other.
        context_events = [event for event in events if event["context"] == context]
        assert [event["method"] for event in context_events] == EVENTS
        assert context_events[0]["navigation"] is not None
        for event in context_events:
            assert event["navigation"] == context_events[0]["navigation"]
            assert event["url"] == "about:blank"
    finally:
        for remove_listener in remove_listeners:
            remove_listener()
        await bidi_session.browsing_context.close(context=context)
        current_session.window_handle = original_handle
