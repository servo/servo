# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.


def main(request, response):
    size = int(request.GET.first(b"size", b"12"))
    brand = request.GET.first(b"brand", b"isom")
    extra = int(request.GET.first(b"extra", b"0"))
    content_type = request.GET.first(b"content_type", b"unknown/unknown")

    headers = []
    if content_type:
        headers.append((b"Content-Type", content_type))

    content = size.to_bytes(4, "big") + b"ftyp" + brand + (b"\x00" * extra)
    return 200, headers, content
