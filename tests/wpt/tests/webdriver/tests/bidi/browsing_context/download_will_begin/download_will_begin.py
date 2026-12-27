import random

import pytest
from webdriver.bidi.modules.script import ContextTarget
from webdriver.error import TimeoutException

from ... import any_int, any_string, recursive_compare

pytestmark = pytest.mark.asyncio

DOWNLOAD_WILL_BEGIN = "browsingContext.downloadWillBegin"
NAVIGATION_STARTED = "browsingContext.navigationStarted"


async def test_unsubscribe(bidi_session, inline, new_tab, wait_for_bidi_events, expect_download_end):
    filename = f"some_file_name{random.random()}.txt"
    download_link = "data:text/plain;charset=utf-8,"
    url = inline(
        f"""<a id="download_link" href="{download_link}" download="{filename}">download</a>"""
    )

    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=url, wait="complete"
    )

    await bidi_session.session.subscribe(events=[DOWNLOAD_WILL_BEGIN])
    await bidi_session.session.unsubscribe(events=[DOWNLOAD_WILL_BEGIN])

    # Track all received events in the events array
    events = []

    async def on_event(method, data):
        events.append(data)

    remove_listener = bidi_session.add_event_listener(DOWNLOAD_WILL_BEGIN, on_event)

    # Expect one downloadEnd event for this test.
    expect_download_end(1)

    await bidi_session.script.evaluate(
        expression="download_link.click()",
        target=ContextTarget(new_tab["context"]),
        await_promise=True,
        user_activation=True,
    )

    with pytest.raises(TimeoutException):
        await wait_for_bidi_events(events, 1, timeout=0.5)

    remove_listener()


async def test_download_attribute(
    bidi_session,
    subscribe_events,
    new_tab,
    inline,
    wait_for_event,
    wait_for_bidi_events,
    wait_for_future_safe,
    expect_download_end,
):
    download_filename = f"download_filename{random.random()}.txt"
    download_link = "data:text/plain;charset=utf-8,"
    page_url = inline(
        f"""<a id="download_link" href="{download_link}" download="{download_filename}">download</a>"""
    )

    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=page_url, wait="complete"
    )

    await subscribe_events(events=[DOWNLOAD_WILL_BEGIN, NAVIGATION_STARTED])

    # Track all received events in the events array
    navigation_started_events = []

    async def on_event(method, data):
        navigation_started_events.append(data)

    remove_listener = bidi_session.add_event_listener(NAVIGATION_STARTED, on_event)

    on_download_will_begin = wait_for_event(DOWNLOAD_WILL_BEGIN)

    # Expect one downloadEnd event for this test.
    expect_download_end(1)

    # Test clicking on a link with a "download" attribute.
    await bidi_session.script.evaluate(
        expression="download_link.click()",
        target=ContextTarget(new_tab["context"]),
        await_promise=True,
        user_activation=True,
    )

    event = await wait_for_future_safe(on_download_will_begin)
    recursive_compare(
        {
            "context": new_tab["context"],
            "download": any_string,
            # downloadWillBegin events created via a link with a download
            # attribute should have a `null` navigation id.
            "navigation": None,
            "suggestedFilename": download_filename,
            "timestamp": any_int,
            "url": download_link,
            **({"userContext": new_tab["userContext"]} if "userContext" in event else {}),
        },
        event,
    )

    # Check that no browsingContext.navigationStarted event was emitted
    with pytest.raises(TimeoutException):
        await wait_for_bidi_events(
            navigation_started_events, 1, timeout=0.5
        )

    remove_listener()


@pytest.mark.parametrize(
    "target", ["_self", "_blank"], ids=["in the same page", "in the other page"]
)
async def test_content_disposition_header(
    bidi_session,
    subscribe_events,
    new_tab,
    inline,
    wait_for_event,
    wait_for_future_safe,
    url,
    expect_download_end,
    target,
):
    content_disposition_filename = f"content_disposition_filename{random.random()}.txt"
    content_disposition_link = url(
        "/webdriver/tests/support/http_handlers/headers.py?"
        + f"header=Content-Disposition:attachment;%20filename={content_disposition_filename}"
    )
    page_url = inline(
        f"""<a id="content_disposition_link" target="{target}" href="{content_disposition_link}">contentdisposition</a>"""
    )

    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=page_url, wait="complete"
    )

    # In some cases Firefox sends an extra navigation event in the temporary browsing context,
    # to filter them out subscribe only in the observed context.
    await subscribe_events(
        events=[DOWNLOAD_WILL_BEGIN, NAVIGATION_STARTED], contexts=[new_tab["context"]]
    )

    # Test clicking on a link which returns a response with a
    # Content-Disposition header.
    on_navigation_started = wait_for_event(NAVIGATION_STARTED)
    on_download_will_begin = wait_for_event(DOWNLOAD_WILL_BEGIN)

    # Expect one downloadEnd event for this test.
    expect_download_end(1)

    await bidi_session.script.evaluate(
        expression="content_disposition_link.click()",
        target=ContextTarget(new_tab["context"]),
        await_promise=True,
        user_activation=True,
    )

    download_event = await wait_for_future_safe(on_download_will_begin)
    recursive_compare(
        {
            "context": new_tab["context"],
            "download": any_string,
            "navigation": any_string,
            "suggestedFilename": content_disposition_filename,
            "timestamp": any_int,
            "url": content_disposition_link,
            **({"userContext": new_tab["userContext"]} if "userContext" in download_event else {}),
        },
        download_event,
    )

    navigation_event = await wait_for_future_safe(on_navigation_started)

    # Check that the navigation id and url are identical for navigationStarted
    # and downloadWillBegin.
    assert download_event["navigation"] == navigation_event["navigation"]
    assert download_event["url"] == navigation_event["url"]


async def test_redirect_to_content_disposition_header(
    bidi_session,
    subscribe_events,
    new_tab,
    inline,
    wait_for_event,
    wait_for_future_safe,
    url,
    expect_download_end,
):
    redirect_filename = f"redirect_filename{random.random()}.txt"
    content_disposition_link = url(
        "/webdriver/tests/support/http_handlers/headers.py?"
        + f"header=Content-Disposition:attachment;%20filename={redirect_filename}"
    )
    redirect_link = url(
        f"/webdriver/tests/support/http_handlers/redirect.py?location={content_disposition_link}"
    )

    page_url = inline(
        f"""<a id="redirect_link" href="{redirect_link}">redirect to download</a>"""
    )

    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=page_url, wait="complete"
    )

    await subscribe_events(events=[DOWNLOAD_WILL_BEGIN, NAVIGATION_STARTED])

    # Test clicking on a link which redirects to a response with a
    # Content-Disposition header.
    on_navigation_started = wait_for_event(NAVIGATION_STARTED)
    on_download_will_begin = wait_for_event(DOWNLOAD_WILL_BEGIN)

    # Expect one downloadEnd event for this test.
    expect_download_end(1)

    await bidi_session.script.evaluate(
        expression="redirect_link.click()",
        target=ContextTarget(new_tab["context"]),
        await_promise=True,
        user_activation=True,
    )

    download_event = await wait_for_future_safe(on_download_will_begin)
    recursive_compare(
        {
            "context": new_tab["context"],
            "download": any_string,
            "navigation": any_string,
            "suggestedFilename": redirect_filename,
            "timestamp": any_int,
            "url": content_disposition_link,
            **({"userContext": new_tab["userContext"]} if "userContext" in download_event else {}),
        },
        download_event,
    )

    navigation_event = await wait_for_future_safe(on_navigation_started)

    # Check that the navigation id is identical for navigationStarted and
    # downloadWillBegin.
    assert download_event["navigation"] == navigation_event["navigation"]
    # The url property will be different, the navigation event will have a url
    # set to the initial redirect url.
    assert navigation_event["url"] == redirect_link


async def test_content_disposition_header_in_iframe(
    bidi_session,
    subscribe_events,
    new_tab,
    inline,
    wait_for_event,
    wait_for_future_safe,
    url,
    expect_download_end,
):
    iframe_filename = f"iframe_filename{random.random()}.txt"
    content_disposition_link = url(
        "/webdriver/tests/support/http_handlers/headers.py?"
        + f"header=Content-Disposition:attachment;%20filename={iframe_filename}"
    )
    page_url = inline(f"""<iframe src="{inline('<div>foo</div>')}"></iframe>""")

    await bidi_session.browsing_context.navigate(
        context=new_tab["context"], url=page_url, wait="complete"
    )

    contexts = await bidi_session.browsing_context.get_tree(root=new_tab["context"])
    iframe_context = contexts[0]["children"][0]["context"]

    await subscribe_events(events=[DOWNLOAD_WILL_BEGIN, NAVIGATION_STARTED])

    on_navigation_started = wait_for_event(NAVIGATION_STARTED)
    on_download_will_begin = wait_for_event(DOWNLOAD_WILL_BEGIN)

    # Expect one downloadEnd event for this test.
    expect_download_end(1)

    # The parent document navigates the iframe to a response with a
    # Content-Disposition header, which starts a download without leaving
    # the page.
    await bidi_session.script.evaluate(
        expression=f"""document.querySelector("iframe").src = "{content_disposition_link}";""",
        target=ContextTarget(new_tab["context"]),
        await_promise=False,
    )

    navigation_event = await wait_for_future_safe(on_navigation_started)
    download_event = await wait_for_future_safe(on_download_will_begin)

    # The download is reported in the navigable which is navigated, which is
    # the iframe, not in the navigable of the document which started it.
    recursive_compare(
        {
            "context": iframe_context,
            "download": any_string,
            "navigation": any_string,
            "suggestedFilename": iframe_filename,
            "timestamp": any_int,
            "url": content_disposition_link,
        },
        download_event,
    )

    assert navigation_event["context"] == iframe_context
    assert download_event["navigation"] == navigation_event["navigation"]
    assert download_event["url"] == navigation_event["url"]
