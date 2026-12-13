#!/usr/bin/python

from http import HTTPStatus

from pywebsocket3.handshake.base import HandshakeException


def web_socket_do_extra_handshake(request):
    if request.protocol == "HTTP/3":
        # A raw HTTP/1 status line would be sent as H3 stream data.
        raise HandshakeException("Reject Extended CONNECT",
                                 HTTPStatus.BAD_REQUEST)
    request.connection.write(b"FOO BAR BAZ\r\n\r\n")


def web_socket_transfer_data(request):
    pass
