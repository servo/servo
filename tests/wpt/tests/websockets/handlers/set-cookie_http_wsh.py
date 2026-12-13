#!/usr/bin/python

from urllib.parse import urlsplit


def web_socket_do_extra_handshake(request):
    query = urlsplit(request.uri).query
    request.extra_headers.extend([
        ("Set-Cookie", f"ws_test_{query}=test; Path=/; HttpOnly"),
        ("Sec-WebSocket-Origin", request.ws_origin),
    ])


def web_socket_transfer_data(request):
    # Expect close from user agent.
    request.ws_stream.receive_message()
