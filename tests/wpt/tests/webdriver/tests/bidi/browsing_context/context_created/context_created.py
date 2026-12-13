import pytest

from webdriver.bidi.modules.script import ContextTarget
from webdriver.error import TimeoutException

from tests.support.sync import AsyncPoll
from .. import assert_browsing_context, find_context_info

pytestmark = pytest.mark.asyncio

CONTEXT_CREATED_EVENT = "browsingContext.contextCreated"
PAGE_EMPTY = "/webdriver/tests/bidi/browsing_context/support/empty.html"


async def test_not_unsubscribed(bidi_session, wait_for_bidi_events):
    await bidi_session.session.subscribe(events=[CONTEXT_CREATED_EVENT])
    await bidi_session.session.unsubscribe(events=[CONTEXT_CREATED_EVENT])

    # Track all received browsingContext.contextCreated events in the events array
    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(CONTEXT_CREATED_EVENT, on_event)

    await bidi_session.browsing_context.create(type_hint="tab")

    with pytest.raises(TimeoutException):
        await wait_for_bidi_events(events, 1, timeout=0.5)

    remove_listener()


@pytest.mark.parametrize("type_hint", ["tab", "window"])
async def test_new_context(bidi_session, wait_for_event, wait_for_future_safe, subscribe_events, type_hint):
    await subscribe_events([CONTEXT_CREATED_EVENT])

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)
    top_level_context = await bidi_session.browsing_context.create(type_hint=type_hint)
    context_info = await wait_for_future_safe(on_entry)
    contexts = await bidi_session.browsing_context.get_tree(root=top_level_context["context"])

    assert_browsing_context(
        context_info,
        top_level_context["context"],
        children=None,
        url="about:blank",
        parent=None,
        user_context="default",
        client_window=contexts[0]["clientWindow"],
        has_planned_navigation=False,
    )


async def test_evaluate_window_open_without_url(bidi_session, subscribe_events, wait_for_event, wait_for_future_safe, top_context):
    await subscribe_events([CONTEXT_CREATED_EVENT])

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)

    await bidi_session.script.evaluate(
        expression="""window.open();""",
        target=ContextTarget(top_context["context"]),
        await_promise=False)

    context_info = await wait_for_future_safe(on_entry)
    contexts = await bidi_session.browsing_context.get_tree()

    assert len(contexts) == 2

    found_context = find_context_info(contexts, context_info["context"])

    assert_browsing_context(
        context_info,
        context=None,
        children=None,
        url="about:blank",
        parent=None,
        original_opener=top_context["context"],
        client_window=found_context["clientWindow"],
        has_planned_navigation=False,
    )


async def test_evaluate_window_open_with_url(bidi_session, subscribe_events, wait_for_event, wait_for_future_safe, inline, top_context):
    url = inline("<div>foo</div>")

    await subscribe_events([CONTEXT_CREATED_EVENT])

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)

    await bidi_session.script.evaluate(
        expression=f"""window.open("{url}");""",
        target=ContextTarget(top_context["context"]),
        await_promise=False)
    context_info = await wait_for_future_safe(on_entry)
    contexts = await bidi_session.browsing_context.get_tree()

    assert len(contexts) == 2

    found_context = find_context_info(contexts, context_info["context"])

    assert_browsing_context(
        context_info,
        context=None,
        children=None,
        url="about:blank",
        parent=None,
        original_opener=top_context["context"],
        client_window=found_context["clientWindow"],
        has_planned_navigation=True,
    )


@pytest.mark.parametrize(
    "url, has_planned_navigation",
    [
        ("about:blank", False),
        ("javascript:void(0)", True),
    ],
    ids=["about_blank", "javascript"],
)
async def test_evaluate_window_open_with_special_url(
    bidi_session,
    subscribe_events,
    wait_for_event,
    wait_for_future_safe,
    top_context,
    url,
    has_planned_navigation,
):
    await subscribe_events([CONTEXT_CREATED_EVENT])

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)

    await bidi_session.script.evaluate(
        expression=f"""window.open("{url}");""",
        target=ContextTarget(top_context["context"]),
        await_promise=False)
    context_info = await wait_for_future_safe(on_entry)
    contexts = await bidi_session.browsing_context.get_tree()

    assert len(contexts) == 2

    found_context = find_context_info(contexts, context_info["context"])

    assert_browsing_context(
        context_info,
        context=None,
        children=None,
        url="about:blank",
        parent=None,
        original_opener=top_context["context"],
        client_window=found_context["clientWindow"],
        has_planned_navigation=has_planned_navigation,
    )


@pytest.mark.parametrize(
    "html",
    [
        "<a id='target' href='{url}' target='_blank'>link</a>",
        "<form action='{url}' target='_blank'><button id='target'>submit</button></form>",
    ],
    ids=["anchor", "form"],
)
@pytest.mark.parametrize("is_about_blank", [True, False], ids=["about_blank", "url"])
async def test_target_blank(
    bidi_session,
    subscribe_events,
    wait_for_event,
    wait_for_future_safe,
    inline,
    url,
    top_context,
    html,
    is_about_blank,
):
    target_url = "about:blank" if is_about_blank else url(PAGE_EMPTY)

    await bidi_session.browsing_context.navigate(
        context=top_context["context"],
        url=inline(html.format(url=target_url)),
        wait="complete",
    )

    await subscribe_events([CONTEXT_CREATED_EVENT])

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)

    await bidi_session.script.evaluate(
        expression="document.getElementById('target').click()",
        target=ContextTarget(top_context["context"]),
        await_promise=False,
        user_activation=True,
    )
    context_info = await wait_for_future_safe(on_entry)
    contexts = await bidi_session.browsing_context.get_tree()

    assert len(contexts) == 2

    found_context = find_context_info(contexts, context_info["context"])

    assert_browsing_context(
        context_info,
        context=None,
        children=None,
        url="about:blank",
        parent=None,
        original_opener=top_context["context"],
        client_window=found_context["clientWindow"],
        has_planned_navigation=not is_about_blank,
    )


@pytest.mark.parametrize("type_hint", ["tab", "window"])
async def test_event_emitted_before_create_returns(
    bidi_session, subscribe_events, type_hint
):
    # Subscribe before assigning the listener, as subscription emits the events
    # for already existing contexts.
    await subscribe_events([CONTEXT_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(CONTEXT_CREATED_EVENT, on_event)

    context = await bidi_session.browsing_context.create(type_hint=type_hint)
    contexts = await bidi_session.browsing_context.get_tree(root=context["context"])

    # If the browsingContext.contextCreated event was emitted after the
    # browsingContext.create command resolved, the array would most likely be
    # empty at this point.
    assert len(events) == 1

    assert_browsing_context(
        events[0],
        context["context"],
        children=None,
        url="about:blank",
        parent=None,
        user_context="default",
        client_window=contexts[0]["clientWindow"],
        has_planned_navigation=False,
    )

    remove_listener()


async def test_navigate_creates_iframes(bidi_session, subscribe_events, top_context, test_page_multiple_frames, wait_for_bidi_events):
    # Subscribe before assigning the listener, as subscription emits the events
    # for already existing contexts.
    await subscribe_events([CONTEXT_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(CONTEXT_CREATED_EVENT, on_event)

    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=test_page_multiple_frames, wait="complete"
    )

    await wait_for_bidi_events(events, 2)

    # Get all browsing contexts from the first tab
    contexts = await bidi_session.browsing_context.get_tree(root=top_context["context"])

    assert len(contexts) == 1
    root_info = contexts[0]
    children_info = root_info["children"]
    assert len(children_info) == 2

    # Note: Live `browsingContext.contextCreated` events are always created with "about:blank":
    # https://github.com/w3c/webdriver-bidi/issues/220#issuecomment-1145785349
    assert_browsing_context(
        events[0],
        children_info[0]["context"],
        children=None,
        url="about:blank",
        parent=root_info["context"],
        client_window=contexts[0]["clientWindow"],
        has_planned_navigation=True,
    )

    assert_browsing_context(
        events[1],
        children_info[1]["context"],
        children=None,
        url="about:blank",
        parent=root_info["context"],
        client_window=contexts[0]["children"][0]["clientWindow"],
        has_planned_navigation=True,
    )

    remove_listener()


async def test_navigate_creates_nested_iframes(bidi_session, subscribe_events, top_context, test_page_nested_frames, wait_for_bidi_events):
    # Subscribe before assigning the listener, as subscription emits the events
    # for already existing contexts.
    await subscribe_events([CONTEXT_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(CONTEXT_CREATED_EVENT, on_event)

    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=test_page_nested_frames, wait="complete"
    )

    await wait_for_bidi_events(events, 2)

    # Get all browsing contexts from the first tab
    contexts = await bidi_session.browsing_context.get_tree(root=top_context["context"])

    assert len(contexts) == 1
    root_info = contexts[0]
    assert len(root_info["children"]) == 1
    child1_info = root_info["children"][0]
    assert len(child1_info["children"]) == 1
    child2_info = child1_info["children"][0]

    # Note: `browsingContext.contextCreated` is always created with "about:blank":
    # https://github.com/w3c/webdriver-bidi/issues/220#issuecomment-1145785349
    assert_browsing_context(
        events[0],
        child1_info["context"],
        children=None,
        url="about:blank",
        parent=root_info["context"],
        client_window=contexts[0]["clientWindow"],
        has_planned_navigation=True,
    )

    assert_browsing_context(
        events[1],
        child2_info["context"],
        children=None,
        url="about:blank",
        parent=child1_info["context"],
        client_window=contexts[0]["children"][0]["clientWindow"],
        has_planned_navigation=True,
    )

    remove_listener()


@pytest.mark.parametrize("is_visible", [True, False], ids=["visible", "not visible"])
async def test_create_lazy_iframe(
    bidi_session,
    subscribe_events,
    wait_for_event,
    wait_for_future_safe,
    inline,
    top_context,
    is_visible,
):
    frame_url = inline("<div>foo</div>")
    # A lazy iframe which is below the viewport only loads its url once it
    # becomes visible.
    spacer = "" if is_visible else "<div style='height: 200vh'></div>"
    url = inline(f"{spacer}<iframe src='{frame_url}' loading='lazy'></iframe>")

    await subscribe_events([CONTEXT_CREATED_EVENT])

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)

    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=url, wait="complete"
    )

    context_info = await wait_for_future_safe(on_entry)

    contexts = await bidi_session.browsing_context.get_tree(root=top_context["context"])

    assert len(contexts) == 1
    root_info = contexts[0]
    assert len(root_info["children"]) == 1

    assert_browsing_context(
        context_info,
        root_info["children"][0]["context"],
        children=None,
        url="about:blank",
        parent=root_info["context"],
        client_window=root_info["clientWindow"],
        has_planned_navigation=True,
    )


async def test_create_lazy_iframe_with_removed_src(
    bidi_session,
    subscribe_events,
    wait_for_event,
    wait_for_future_safe,
    inline,
    new_tab,
):
    frame_url = inline("<div>foo</div>")
    # The spacer keeps the iframe below the viewport, so its load is deferred
    # until it is scrolled into view.
    url = inline(
        f"""<div style='height: 200vh'></div>
        <iframe id='frame' src='{frame_url}' loading='lazy'></iframe>
        <script>document.getElementById('frame').removeAttribute('src');</script>"""
    )

    await subscribe_events([CONTEXT_CREATED_EVENT])

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)

    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=url, wait="complete"
    )

    context_info = await wait_for_future_safe(on_entry)

    contexts = await bidi_session.browsing_context.get_tree(root=new_tab["context"])

    assert len(contexts) == 1
    root_info = contexts[0]
    assert len(root_info["children"]) == 1

    # The planned navigation is computed from the src attribute on insertion.
    assert_browsing_context(
        context_info,
        root_info["children"][0]["context"],
        children=None,
        url="about:blank",
        parent=root_info["context"],
        client_window=root_info["clientWindow"],
        has_planned_navigation=True,
    )


@pytest.mark.parametrize(
    "html, has_planned_navigation",
    [
        ("<iframe></iframe>", False),
        ("<iframe src=''></iframe>", False),
        ("<iframe src='about:blank'></iframe>", False),
        ("<iframe src='{url}'></iframe>", True),
        ("<iframe srcdoc='<div>foo</div>'></iframe>", True),
        # The srcdoc attribute takes precedence over the src attribute.
        ("<iframe src='about:blank' srcdoc='<div>foo</div>'></iframe>", True),
        ("<iframe src='javascript:void(0)' srcdoc=''></iframe>", True),
        ("<iframe src='javascript:void(0)'></iframe>", True),
        ("<object type='text/html' data='about:blank'></object>", False),
        ("<object type='text/html' data='{url}'></object>", True),
        ("<embed type='text/html' src='{url}'>", True),
    ],
    ids=[
        "iframe_without_src",
        "iframe_with_empty_src",
        "iframe_with_about_blank",
        "iframe_with_url",
        "iframe_with_srcdoc",
        "iframe_with_srcdoc_and_about_blank",
        "iframe_with_srcdoc_and_javascript_url",
        "iframe_with_javascript_url",
        "object_with_about_blank",
        "object_with_url",
        "embed_with_url",
    ],
)
async def test_navigate_creates_child_context(
    bidi_session,
    subscribe_events,
    wait_for_event,
    wait_for_future_safe,
    inline,
    top_context,
    html,
    has_planned_navigation,
):
    frame_url = inline("<div>foo</div>")
    url = inline(html.format(url=frame_url))

    await subscribe_events([CONTEXT_CREATED_EVENT])

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)

    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=url, wait="complete"
    )

    context_info = await wait_for_future_safe(on_entry)

    contexts = await bidi_session.browsing_context.get_tree(root=top_context["context"])

    assert len(contexts) == 1
    root_info = contexts[0]
    assert len(root_info["children"]) == 1

    assert_browsing_context(
        context_info,
        root_info["children"][0]["context"],
        children=None,
        url="about:blank",
        parent=root_info["context"],
        client_window=root_info["clientWindow"],
        has_planned_navigation=has_planned_navigation,
    )


@pytest.mark.parametrize("fragment", ["", "#foo"], ids=["same_url", "same_url_with_fragment"])
async def test_iframe_with_ancestor_url(
    bidi_session,
    subscribe_events,
    wait_for_event,
    wait_for_future_safe,
    inline,
    top_context,
    fragment,
):
    url = inline("<div>foo</div>")
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=url, wait="complete"
    )

    # Browsers allow a document to embed itself once, so load the URL into a
    # frame first to have two ancestors with it.
    await bidi_session.script.evaluate(
        expression="""
            document.body.appendChild(document.createElement("iframe"));
            undefined;
        """,
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )
    contexts = await bidi_session.browsing_context.get_tree(root=top_context["context"])
    frame = contexts[0]["children"][0]
    await bidi_session.browsing_context.navigate(
        context=frame["context"], url=url, wait="complete"
    )

    await subscribe_events([CONTEXT_CREATED_EVENT])

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)

    # An iframe whose URL equals (ignoring fragments) the URL of its ancestors
    # is not navigated.
    await bidi_session.script.evaluate(
        expression=f"""
            const iframe = document.createElement("iframe");
            iframe.src = location.href + "{fragment}";
            document.body.appendChild(iframe);
        """,
        target=ContextTarget(frame["context"]),
        await_promise=False,
    )

    context_info = await wait_for_future_safe(on_entry)

    contexts = await bidi_session.browsing_context.get_tree(root=frame["context"])

    assert len(contexts) == 1
    frame_info = contexts[0]
    assert len(frame_info["children"]) == 1

    assert_browsing_context(
        context_info,
        frame_info["children"][0]["context"],
        children=None,
        url="about:blank",
        parent=frame_info["context"],
        client_window=frame_info["clientWindow"],
        has_planned_navigation=False,
    )


async def test_append_iframe_without_src(
    bidi_session,
    subscribe_events,
    wait_for_event,
    wait_for_future_safe,
    inline,
    top_context,
):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=inline("<div>foo</div>"), wait="complete"
    )

    await subscribe_events([CONTEXT_CREATED_EVENT])

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)

    iframe_url = inline("<div>foo</div>")
    await bidi_session.script.evaluate(
        expression=f"""
            const iframe = document.createElement("iframe");
            document.body.appendChild(iframe);
            iframe.src = "{iframe_url}";
        """,
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )

    context_info = await wait_for_future_safe(on_entry)

    contexts = await bidi_session.browsing_context.get_tree(root=top_context["context"])

    assert len(contexts) == 1
    root_info = contexts[0]
    assert len(root_info["children"]) == 1

    assert_browsing_context(
        context_info,
        root_info["children"][0]["context"],
        children=None,
        url="about:blank",
        parent=root_info["context"],
        client_window=root_info["clientWindow"],
        has_planned_navigation=False,
    )


async def test_subscribe_to_one_context(
    bidi_session, subscribe_events, top_context, test_page_same_origin_frame, wait_for_bidi_events
):
    # Subscribe to a specific context
    await subscribe_events(
        events=[CONTEXT_CREATED_EVENT], contexts=[top_context["context"]]
    )

    # Track all received browsingContext.contextCreated events in the events array
    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(CONTEXT_CREATED_EVENT, on_event)

    await bidi_session.browsing_context.create(type_hint="tab")

    # Make sure we didn't receive the event for the new tab
    with pytest.raises(TimeoutException):
        await wait_for_bidi_events(events, 1, timeout=0.5)

    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=test_page_same_origin_frame, wait="complete"
    )

    # Make sure we received the event for the iframe
    await wait_for_bidi_events(events, 1)

    remove_listener()


@pytest.mark.parametrize("type_hint", ["tab", "window"])
async def test_new_user_context(
    bidi_session,
    wait_for_event,
    wait_for_future_safe,
    subscribe_events,
    create_user_context,
    type_hint,
):
    # Subscribe before assigning the listener, as subscription emits the events
    # for already existing contexts.
    await subscribe_events([CONTEXT_CREATED_EVENT])

    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(CONTEXT_CREATED_EVENT, on_event)

    user_context = await create_user_context()
    assert len(events) == 0

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)
    context = await bidi_session.browsing_context.create(
        type_hint=type_hint, user_context=user_context
    )
    contexts = await bidi_session.browsing_context.get_tree(root=context["context"])
    context_info = await wait_for_future_safe(on_entry)

    assert len(events) == 1

    assert_browsing_context(
        context_info,
        context["context"],
        children=None,
        url="about:blank",
        parent=None,
        user_context=user_context,
        client_window=contexts[0]["clientWindow"],
        has_planned_navigation=False,
    )

    remove_listener()


@pytest.mark.parametrize("type_hint", ["tab", "window"])
async def test_client_window(bidi_session, wait_for_event, wait_for_future_safe, subscribe_events, type_hint):
    await subscribe_events([CONTEXT_CREATED_EVENT])

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)
    top_level_context = await bidi_session.browsing_context.create(type_hint=type_hint)
    context_info = await wait_for_future_safe(on_entry)
    contexts = await bidi_session.browsing_context.get_tree(root=top_level_context["context"])

    assert_browsing_context(
        context_info,
        top_level_context["context"],
        children=None,
        url="about:blank",
        parent=None,
        user_context="default",
        client_window=contexts[0]["clientWindow"],
        has_planned_navigation=False,
    )


@pytest.mark.parametrize("type_hint", ["tab", "window"])
async def test_context_is_ready_after_event(
    bidi_session, subscribe_events, wait_for_event, wait_for_future_safe, type_hint
):
    await subscribe_events(events=[CONTEXT_CREATED_EVENT])

    on_entry = wait_for_event(CONTEXT_CREATED_EVENT)

    try:
        await bidi_session.browsing_context.create(type_hint=type_hint)
        context_info = await wait_for_future_safe(on_entry)

        result = await bidi_session.script.evaluate(
            expression="document.readyState",
            target=ContextTarget(context_info["context"]),
            await_promise=False
        )

        # Make sure that the script successfully runs in the newly created context
        # when "browsingContext.contextCreated" event is sent.
        assert result["value"] == "complete"
    finally:
        await bidi_session.browsing_context.close(context=context_info["context"])
