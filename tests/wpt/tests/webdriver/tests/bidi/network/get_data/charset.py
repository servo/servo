import base64
from urllib.parse import quote_from_bytes

import pytest

pytestmark = pytest.mark.asyncio


@pytest.mark.parametrize("charset", [None, "utf-8", "iso-8859-15", "fakeCharset"])
async def test_request_charset(
    bidi_session,
    url,
    setup_collected_data,
    charset,
):
    expected_text = "Ü (lowercase ü)"

    if charset is None:
        test_url = url(
            f"/webdriver/tests/support/http_handlers/charset.py?content={expected_text}"
        )
    else:
        test_url = url(
            f"/webdriver/tests/support/http_handlers/charset.py?content={expected_text}&charset={charset}"
        )

    [request, _] = await setup_collected_data(fetch_url=test_url)
    data = await bidi_session.network.get_data(request=request, data_type="response")

    assert data["type"] == "string"
    # Regardless of the charset provided in the response, the text should always
    # be decoded as utf-8.
    assert data["value"] == expected_text


@pytest.mark.parametrize("charset", [None, "utf-8"])
async def test_response_invalid_utf8(
    bidi_session,
    url,
    setup_collected_data,
    charset,
):
    content = b"invalid \xc3\x28 utf-8 \xff"

    query = f"content={quote_from_bytes(content)}"
    if charset is not None:
        query += f"&charset={charset}"
    test_url = url(f"/webdriver/tests/support/http_handlers/charset.py?{query}")

    [request, _] = await setup_collected_data(fetch_url=test_url)
    data = await bidi_session.network.get_data(request=request, data_type="response")

    # Bytes which are not valid UTF-8 should be serialized as base64, regardless
    # of the charset provided in the response.
    assert data["type"] == "base64"
    assert base64.b64decode(data["value"]) == content
