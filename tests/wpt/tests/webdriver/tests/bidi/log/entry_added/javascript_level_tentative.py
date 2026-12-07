import pytest

from . import create_javascript_error

pytestmark = pytest.mark.asyncio


# Browsers can report their own warnings about script, such as the ones that HTML suggests for invalid import maps, but
# javascript entries are for uncaught errors, which are reported with the "error" level.
#
# Tentative: whether and how browsers report their own messages isn't specified yet (see the issue about
# implementation-defined log types in the log.entryAdded section), and this only tests something in browsers that warn.
async def test_only_errors(
    bidi_session, subscribe_events, top_context, inline, wait_for_bidi_events
):
    javascript_entries = []

    async def on_event(method, data):
        if data["type"] == "javascript":
            javascript_entries.append(data)

    remove_listener = bidi_session.add_event_listener("log.entryAdded", on_event)
    await subscribe_events(events=["log.entryAdded"])

    # HTML ignores an empty specifier key and an address that isn't a string, and says that user agents may warn.
    url = inline("""<script type="importmap">{"imports": {"": "/foo.js", "bar": 1}}</script>""")
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=url, wait="complete"
    )

    expected_text = await create_javascript_error(bidi_session, top_context)
    await wait_for_bidi_events(javascript_entries, 1)

    assert javascript_entries[0]["level"] == "error"
    assert javascript_entries[0]["text"] == expected_text

    remove_listener()
