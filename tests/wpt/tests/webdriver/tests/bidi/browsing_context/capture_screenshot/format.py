import pytest

from webdriver.bidi.modules.browsing_context import FormatOptions

pytestmark = pytest.mark.asyncio

PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
JPEG_SIGNATURE = b"\xff\xd8\xff"


async def test_format_type(bidi_session, top_context, inline):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"],
        url=inline("<div style='margin-top:2000px'>foo</div>"),
        wait="complete")

    png_screenshot = await bidi_session.browsing_context.capture_screenshot(
        context=top_context["context"],
        format=FormatOptions(type="image/png"))
    jpeg_screenshot = await bidi_session.browsing_context.capture_screenshot(
        context=top_context["context"],
        format=FormatOptions(type="image/jpeg"))

    assert png_screenshot != jpeg_screenshot


async def test_format_quality(bidi_session, top_context, inline):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"],
        url=inline("<div style='margin-top:2000px'>foo</div>"),
        wait="complete")

    jpeg_quality_screenshot = await bidi_session.browsing_context.capture_screenshot(
        context=top_context["context"],
        format=FormatOptions(type="image/jpeg",quality=0.1))
    jpeg_high_quality_screenshot = await bidi_session.browsing_context.capture_screenshot(
        context=top_context["context"],
        format=FormatOptions(type="image/jpeg",quality=1))

    assert jpeg_quality_screenshot != jpeg_high_quality_screenshot

    assert len(jpeg_high_quality_screenshot) > len(jpeg_quality_screenshot)


@pytest.mark.parametrize("type, signature", [
    ("image/png", PNG_SIGNATURE),
    ("image/jpeg", JPEG_SIGNATURE),
    ("IMAGE/JPEG", JPEG_SIGNATURE),
    ("image/invalid", PNG_SIGNATURE),
], ids=["png", "jpeg", "jpeg_uppercase", "unsupported_falls_back_to_png"])
async def test_format_type_encoding(bidi_session, top_context, inline, type, signature):
    await bidi_session.browsing_context.navigate(
        context=top_context["context"],
        url=inline("<div style='margin-top:2000px'>foo</div>"),
        wait="complete")

    screenshot = await bidi_session.browsing_context.capture_screenshot(
        context=top_context["context"],
        format=FormatOptions(type=type))

    # The client returns the decoded image data.
    assert screenshot.startswith(signature)
