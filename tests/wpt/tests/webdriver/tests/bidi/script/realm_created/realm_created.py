# META: timeout=long

import pytest
from webdriver.bidi.modules.script import (
    ContextTarget,
    RealmTarget,
)
from webdriver.error import TimeoutException

from tests.support.sync import AsyncPoll

from ... import any_string, recursive_compare
from .. import create_sandbox


pytestmark = pytest.mark.asyncio

REALM_CREATED_EVENT = "script.realmCreated"


async def test_unsubscribe(bidi_session):
    await bidi_session.session.subscribe(events=[REALM_CREATED_EVENT])
    await bidi_session.session.unsubscribe(events=[REALM_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    await bidi_session.browsing_context.create(type_hint="tab")

    assert len(events) == 0

    remove_listener()


@pytest.mark.parametrize("type_hint", ["window", "tab"])
async def test_create_context(bidi_session, subscribe_events, type_hint, wait_for_bidi_events):
    await subscribe_events(events=[REALM_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    new_context = await bidi_session.browsing_context.create(type_hint=type_hint)

    await wait_for_bidi_events(events, 1, equal_check=False)

    result = await bidi_session.script.get_realms(context=new_context["context"])

    assert events[-1] == result[0]

    remove_listener()


async def test_navigate(bidi_session, subscribe_events, inline, new_tab):
    await subscribe_events(events=[REALM_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline("<div>foo</div>"), wait="complete"
    )

    result = await bidi_session.script.get_realms(context=new_tab["context"])

    assert events[-1] == result[0]

    remove_listener()


async def test_navigate_cross_origin(bidi_session, subscribe_events, inline, new_tab):
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline("<div>foo</div>"), wait="complete"
    )

    await subscribe_events(events=[REALM_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline("<div>foo</div><script>0</script>", domain="alt"), wait="complete"
    )

    result = await bidi_session.script.get_realms(context=new_tab["context"])

    assert events[-1] == result[0]

    remove_listener()


@pytest.mark.parametrize("domain", ["", "alt"], ids=["same_origin", "cross_origin"])
async def test_navigate_without_script(
    bidi_session, subscribe_events, inline, new_tab, domain
):
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline("<div>foo</div><script>0</script>"), wait="complete"
    )

    await subscribe_events(events=[REALM_CREATED_EVENT], contexts=[new_tab["context"]])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    # The new document has a realm even though it doesn't run script, and the
    # event comes without anything asking for the realm.
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline("<div>bar</div>", domain=domain), wait="complete"
    )

    result = await bidi_session.script.get_realms(context=new_tab["context"])

    assert events[-1] == result[0]

    remove_listener()


async def test_reload(bidi_session, subscribe_events, new_tab, inline):
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline("<div>foo</div>"), wait="complete"
    )

    await subscribe_events(events=[REALM_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    await bidi_session.browsing_context.reload(
        context=new_tab["context"], wait="complete"
    )

    result = await bidi_session.script.get_realms(context=new_tab["context"])

    assert events[-1] == result[0]

    remove_listener()


@pytest.mark.parametrize("method", ["evaluate", "call_function"])
async def test_sandbox(
    bidi_session, subscribe_events, new_tab, wait_for_event, wait_for_future_safe, test_origin, method
):
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=test_origin, wait="complete"
    )
    await subscribe_events(events=[REALM_CREATED_EVENT])

    on_realm_created = wait_for_event(REALM_CREATED_EVENT)

    sandbox_name = "Test"
    sandbox_realm = await create_sandbox(
        bidi_session, new_tab["context"], sandbox_name, method
    )

    event = await wait_for_future_safe(on_realm_created)

    assert event == {
        "context": new_tab["context"],
        **({"userContext": new_tab["userContext"]} if "userContext" in event else {}),
        "origin": test_origin,
        "realm": sandbox_realm,
        "sandbox": sandbox_name,
        "type": "window",
    }


@pytest.mark.parametrize("domain", ["", "alt"], ids=["same_origin", "cross_origin"])
async def test_iframe(bidi_session, subscribe_events, top_context, inline, domain, iframe):
    await subscribe_events(events=[REALM_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    frame_html = "<div>foo</div>"
    url = inline(iframe(frame_html), domain=domain)
    await bidi_session.browsing_context.navigate(
        url=url, context=top_context["context"], wait="complete"
    )

    realms = await bidi_session.script.get_realms()

    for realm in realms:
        # Find the relevant event for the specific realm
        event = [item for item in events if item["realm"] == realm["realm"]]
        assert event[0] == realm

    remove_listener()


@pytest.mark.parametrize("domain", ["", "alt"], ids=["same_origin", "cross_origin"])
async def test_iframe_without_script(
    bidi_session, subscribe_events, wait_for_bidi_events, new_tab, inline, iframe, domain
):
    await subscribe_events(events=[REALM_CREATED_EVENT], contexts=[new_tab["context"]])

    frame_events = []

    async def on_event(method, data):
        if data["context"] != new_tab["context"]:
            frame_events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    # Neither document runs script.
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline(iframe("<div>foo</div>", domain=domain)), wait="complete"
    )

    # The frame's realm is reported without anything asking for it.
    await wait_for_bidi_events(frame_events, 1, equal_check=False)

    contexts = await bidi_session.browsing_context.get_tree(root=new_tab["context"])
    frame_context = contexts[0]["children"][0]["context"]
    result = await bidi_session.script.get_realms(context=frame_context)

    assert frame_events[-1] == result[0]

    remove_listener()


@pytest.mark.parametrize("domain", ["", "alt"], ids=["same_origin", "cross_origin"])
async def test_iframe_navigate(
    bidi_session, subscribe_events, new_tab, inline, iframe, domain
):
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline(iframe("<div>foo</div><script>0</script>")), wait="complete"
    )

    contexts = await bidi_session.browsing_context.get_tree(root=new_tab["context"])
    frame_context = contexts[0]["children"][0]["context"]

    await subscribe_events(events=[REALM_CREATED_EVENT], contexts=[new_tab["context"]])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    await bidi_session.browsing_context.navigate(
        context=frame_context, url=inline("<div>bar</div>", domain=domain), wait="complete"
    )

    result = await bidi_session.script.get_realms(context=frame_context)

    # Firefox sends additionally an event for an intermediate realm,
    # so assert the last event received after the navigation.
    assert events[-1] == result[0]

    remove_listener()


async def test_subscribe_to_one_context(
    bidi_session, subscribe_events, wait_for_bidi_events, new_tab, inline, top_context
):
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline("<div>foo</div>"), wait="complete"
    )

    # Subscribe to a specific context
    await subscribe_events(events=[REALM_CREATED_EVENT], contexts=[new_tab["context"]])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=inline("<div>foo</div>"), wait="complete"
    )

    # Make sure we didn't receive the event for the top context
    with pytest.raises(TimeoutException):
        await wait_for_bidi_events(events, 1, timeout=0.5)

    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline("<div>foo</div>"), wait="complete"
    )

    result = await bidi_session.script.get_realms(context=new_tab["context"])

    # Firefox sends additionally an event for an intermediate realm,
    # so assert the last event received after the navigation.
    assert events[-1] == result[0]

    remove_listener()


async def test_subscribe_to_child_context(
    bidi_session,
    subscribe_events,
    wait_for_bidi_events,
    new_tab,
    inline,
):
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline("<div>foo</div><script>0</script>"), wait="complete"
    )

    # Add two frames, each with a realm, once the page has loaded.
    frame_url = inline("<script>1</script>")
    await bidi_session.script.evaluate(
        expression=f"""Promise.all([0, 1].map(() => new Promise(resolve => {{
            const frame = document.createElement("iframe");
            frame.onload = resolve;
            frame.src = "{frame_url}";
            document.body.append(frame);
        }})))""",
        target=ContextTarget(new_tab["context"]),
        await_promise=True,
    )

    contexts = await bidi_session.browsing_context.get_tree(root=new_tab["context"])
    assert len(contexts[0]["children"]) == 2
    frame_1 = contexts[0]["children"][0]
    frame_2 = contexts[0]["children"][1]

    existing_realms = {realm["realm"] for realm in await bidi_session.script.get_realms()}

    events = []

    async def on_event(method, data):
        if data["realm"] not in existing_realms:
            events.append(data)

    remove_listener = bidi_session.add_event_listener(REALM_CREATED_EVENT, on_event)

    # A subscription made with a child context applies to its top-level context,
    # so a new realm in a sibling frame is reported.
    await subscribe_events(events=[REALM_CREATED_EVENT], contexts=[frame_1["context"]])

    url = inline("<script>3</script>")
    await bidi_session.script.evaluate(
        expression=f"document.querySelectorAll('iframe')[1].src = '{url}'",
        target=ContextTarget(new_tab["context"]),
        await_promise=False,
    )
    await wait_for_bidi_events(events, 1)
    assert len(events) == 1

    result = await bidi_session.script.get_realms(context=frame_2["context"])
    assert events[0] == result[0]

    remove_listener()


@pytest.mark.parametrize("method", ["evaluate", "call_function"])
async def test_script_when_realm_is_created(
    bidi_session, subscribe_events, new_tab, wait_for_event, wait_for_future_safe, inline, method
):
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline("<div>foo</div>"), wait="complete"
    )
    await subscribe_events(events=[REALM_CREATED_EVENT])

    on_realm_created = wait_for_event(REALM_CREATED_EVENT)

    await bidi_session.browsing_context.reload(context=new_tab["context"])

    realm_info = await wait_for_future_safe(on_realm_created)

    # Validate that it's possible to execute the script
    # as soon as a realm is created.
    if method == "evaluate":
        result = await bidi_session.script.evaluate(
            expression="1 + 2",
            await_promise=False,
            target=RealmTarget(realm_info["realm"]),
        )
    else:
        result = await bidi_session.script.call_function(
            function_declaration="() => 1 + 2",
            await_promise=False,
            target=RealmTarget(realm_info["realm"]),
        )

    assert result == {"type": "number", "value": 3}


async def test_dedicated_worker(
    bidi_session,
    subscribe_events,
    top_context,
    wait_for_bidi_events,
    inline,
):
    await subscribe_events(events=[REALM_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        if data["type"] == "dedicated-worker":
            events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    worker_url = inline("console.log('dedicated worker')", doctype="js")
    url = inline(
        f"<script>const worker = new Worker('{worker_url}');</script>")
    await bidi_session.browsing_context.navigate(
        url=url, context=top_context["context"], wait="complete"
    )

    await wait_for_bidi_events(events, 1)
    remove_listener()

    assert len(events) == 1

    window_realms = await bidi_session.script.get_realms(
        context=top_context["context"], type="window"
    )

    recursive_compare(
        {
            "type": "dedicated-worker",
            "realm": any_string,
            "origin": worker_url,
            "owners": [window_realms[0]["realm"]],
        },
        events[0],
    )


async def test_shared_worker(
    bidi_session,
    subscribe_events,
    top_context,
    wait_for_bidi_events,
    inline,
):
    await subscribe_events(events=[REALM_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        if data["type"] == "shared-worker":
            events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    worker_url = inline("console.log('shared worker')", doctype="js")
    url = inline(
        f"""<script>
        const worker = new SharedWorker('{worker_url}');
    </script>"""
    )
    await bidi_session.browsing_context.navigate(
        url=url, context=top_context["context"], wait="complete"
    )

    await wait_for_bidi_events(events, 1)
    remove_listener()

    assert len(events) == 1

    recursive_compare(
        {
            "type": "shared-worker",
            "realm": any_string,
            "origin": worker_url,
        },
        events[0],
    )


async def test_service_worker(
    bidi_session,
    subscribe_events,
    top_context,
    wait_for_bidi_events,
    inline,
):
    await subscribe_events(events=[REALM_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        if data["type"] == "service-worker":
            events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    worker_url = inline("console.log('service worker')", doctype="js")
    url = inline(
        f"""<script>
        window.onRegistration =
          navigator.serviceWorker.register('{worker_url}');
        navigator.serviceWorker.startMessages();
    </script>"""
    )
    await bidi_session.browsing_context.navigate(
        url=url, context=top_context["context"], wait="complete"
    )

    await wait_for_bidi_events(events, 1)
    remove_listener()

    assert len(events) == 1

    recursive_compare(
        {
            "type": "service-worker",
            "realm": any_string,
            "origin": worker_url,
        },
        events[0],
    )

    # Unregister the service worker registration.
    await bidi_session.script.evaluate(
        expression="""window.onRegistration.then(r => r.unregister())""",
        await_promise=True,
        target=ContextTarget(top_context["context"]),
    )


async def test_existing_realms_after_traverse_history(
    bidi_session, configuration, subscribe_events, wait_for_bidi_events, new_tab, inline
):
    frame_url = inline("<script>1</script>", domain="alt")
    url = inline(f"<div>first</div><script>0</script><iframe src='{frame_url}'></iframe>")
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=url, wait="complete"
    )
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline("<div>second</div><script>2</script>", domain="alt"), wait="complete"
    )
    await bidi_session.browsing_context.traverse_history(context=new_tab["context"], delta=-1)

    # traverseHistory doesn't wait for the traversal yet: https://github.com/w3c/webdriver-bidi/issues/94
    async def check_traversed(_):
        contexts = await bidi_session.browsing_context.get_tree(root=new_tab["context"])
        assert contexts[0]["url"] == url
        assert [child["url"] for child in contexts[0]["children"]] == [frame_url]
        return contexts

    wait = AsyncPoll(bidi_session, timeout=2 * configuration["timeout_multiplier"])
    contexts = await wait.until(check_traversed)
    frame_context = contexts[0]["children"][0]["context"]

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(REALM_CREATED_EVENT, on_event)

    # The subscription reports the realms of the documents that are in the tab
    # now, and no others.
    await subscribe_events(events=[REALM_CREATED_EVENT], contexts=[new_tab["context"]])
    await wait_for_bidi_events(events, 2)

    for context in [new_tab["context"], frame_context]:
        result = await bidi_session.script.get_realms(context=context)
        assert [event for event in events if event["context"] == context] == result

    remove_listener()


async def test_dedicated_worker_subscribe_to_one_context(
    bidi_session,
    subscribe_events,
    wait_for_bidi_events,
    new_tab,
    top_context,
    inline,
):
    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=inline("<div>foo</div>"), wait="complete"
    )
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=inline("<div>bar</div>"), wait="complete"
    )

    await subscribe_events(events=[REALM_CREATED_EVENT], contexts=[new_tab["context"]])

    events = []

    async def on_event(method, data):
        if data["type"] == "dedicated-worker":
            events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    worker_url = inline("console.log('dedicated worker')", doctype="js")
    url = inline(
        f"<script>const worker = new Worker('{worker_url}');</script>")
    await bidi_session.browsing_context.navigate(
        url=url, context=new_tab["context"], wait="complete"
    )

    await wait_for_bidi_events(events, 1)

    assert len(events) == 1

    window_realms = await bidi_session.script.get_realms(
        context=new_tab["context"], type="window"
    )

    recursive_compare(
        {
            "type": "dedicated-worker",
            "realm": any_string,
            "origin": worker_url,
            "owners": [window_realms[0]["realm"]],
        },
        events[0],
    )

    # Empty the events array
    events = []

    # Create a worker in the second browsing context
    worker_url_2 = inline("console.log('dedicated worker 2')", doctype="js")
    url_2 = inline(
        f"<script>const worker = new Worker('{worker_url_2}');</script>")
    await bidi_session.browsing_context.navigate(
        url=url_2, context=top_context["context"], wait="complete"
    )

    # Check that no realm created event was emitted.
    with pytest.raises(TimeoutException):
        await wait_for_bidi_events(events, 1, timeout=0.5)

    remove_listener()


async def test_dedicated_worker_subscribe_to_user_context(
    bidi_session,
    subscribe_events,
    wait_for_bidi_events,
    create_user_context,
    inline,
):
    user_context_a = await create_user_context()
    context_a = await bidi_session.browsing_context.create(
        type_hint="tab", user_context=user_context_a
    )

    await bidi_session.browsing_context.navigate(
        context=context_a["context"], url=inline("<div>foo</div>"), wait="complete"
    )

    await subscribe_events(events=[REALM_CREATED_EVENT], user_contexts=[user_context_a])

    events = []

    async def on_event(method, data):
        if data["type"] == "dedicated-worker":
            events.append(data)

    remove_listener = bidi_session.add_event_listener(
        REALM_CREATED_EVENT, on_event)

    worker_url = inline("console.log('dedicated worker')", doctype="js")
    url = inline(
        f"<script>const worker = new Worker('{worker_url}');</script>")
    await bidi_session.browsing_context.navigate(
        url=url, context=context_a["context"], wait="complete"
    )

    await wait_for_bidi_events(events, 1)

    assert len(events) == 1

    window_realms = await bidi_session.script.get_realms(
        context=context_a["context"], type="window"
    )

    recursive_compare(
        {
            "type": "dedicated-worker",
            "realm": any_string,
            "origin": worker_url,
            "owners": [window_realms[0]["realm"]],
        },
        events[0],
    )

    # Empty the events array
    events = []

    # Create a context in the default user context
    context_b = await bidi_session.browsing_context.create(type_hint="tab")

    # Create a worker owned by the context in the default user context.
    worker_url_2 = inline("console.log('dedicated worker 2')", doctype="js")
    url_2 = inline(
        f"<script>const worker = new Worker('{worker_url_2}');</script>")
    await bidi_session.browsing_context.navigate(
        url=url_2, context=context_b["context"], wait="complete"
    )

    # Check that no realm created event was emitted.
    with pytest.raises(TimeoutException):
        await wait_for_bidi_events(events, 1, timeout=0.5)

    remove_listener()
