import asyncio
from contextlib import suppress

import pytest
import websockets

from tests.support.classic.asserts import assert_success

pytestmark = pytest.mark.asyncio

# Tentative: WebDriver BiDi only closes a session's WebSocket connections in
# "cleanup the session", which doesn't run when the session ends through
# WebDriver classic. https://github.com/w3c/webdriver-bidi/issues/1174


def close_window(session):
    return session.transport.send(
        "DELETE", "session/{session_id}/window".format(**vars(session)))


@pytest.mark.capabilities({"webSocketUrl": True})
async def test_close_last_window_closes_connection(session):
    websocket = await websockets.connect(session.capabilities["webSocketUrl"])
    try:
        try:
            assert len(session.handles) == 1
            assert_success(close_window(session), [])
        finally:
            # Closing the last window ended the session. Tell the test harness,
            # so that it creates a new session for the next test.
            session.end()

        with pytest.raises(websockets.exceptions.ConnectionClosed):
            await asyncio.wait_for(websocket.recv(), timeout=5)
    finally:
        with suppress(websockets.exceptions.ConnectionClosed):
            await websocket.close()
