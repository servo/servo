import pytest
import pytest_asyncio
from webdriver.bidi.modules.script import ContextTarget

pytestmark = pytest.mark.asyncio


# The page's changes to built-ins and DOM methods last until it goes away, and a later test can use the same browsing
# context without navigating it.
@pytest_asyncio.fixture(autouse=True)
async def navigate_away_after_test(bidi_session, top_context):
    yield
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url="about:blank", wait="complete"
    )


# Tentative: these are built-ins that the spec's serialization uses in a way that page script can observe, and that
# browsers don't agree on.
# - Arrays, sets and maps are serialized with IteratorToList(GetIterator()) on the iterators that CreateArrayIterator(),
#   CreateSetIterator() and CreateMapIterator() return, which calls next() methods that page script can replace.
# - A date is serialized with Call(Date.prototype.toISOString, value), which doesn't say whether that's the built-in
#   function or the property's current value.
# See https://github.com/w3c/webdriver-bidi/issues/1240.


# The page creates the values first, since creating a set or a map from an array iterates the array.
REPLACED_NEXT_SCRIPT = """
    window.values = [[1, 2], new Set([3]), new Map([[4, 5]])];
    for (const iterator of [[][Symbol.iterator](), new Set()[Symbol.iterator](), new Map()[Symbol.iterator]()])
        Object.getPrototypeOf(iterator).next = () => ({ done: true, value: undefined });
"""


async def test_replaced_iterator_next(bidi_session, top_context, inline):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"], url=inline(f"<script>{REPLACED_NEXT_SCRIPT}</script>"), wait="complete"
    )

    result = await bidi_session.script.evaluate(
        expression="window.values",
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )
    assert result == {
        "type": "array",
        "value": [
            {"type": "array", "value": [{"type": "number", "value": 1}, {"type": "number", "value": 2}]},
            {"type": "set", "value": [{"type": "number", "value": 3}]},
            {"type": "map", "value": [[{"type": "number", "value": 4}, {"type": "number", "value": 5}]]},
        ],
    }


async def test_replaced_date_to_iso_string(bidi_session, top_context, inline):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"],
        url=inline("<script>Date.prototype.toISOString = () => 'page'</script>"),
        wait="complete",
    )

    result = await bidi_session.script.evaluate(
        expression="new Date(0)",
        target=ContextTarget(top_context["context"]),
        await_promise=False,
    )
    assert result == {"type": "date", "value": "1970-01-01T00:00:00.000Z"}
