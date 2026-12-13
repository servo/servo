import time


def main(request, response):
    token = request.GET.first(b"token")
    with request.server.stash.lock:
        count = request.server.stash.take(token) or 0
        if b"count" not in request.GET:
            count += 1
        request.server.stash.put(token, count)

    headers = [(b"Cache-Control", b"no-store")]
    if b"count" in request.GET:
        return 200, headers + [(b"Content-Type", b"text/plain")], str(count)

    if b"server_slow" in request.GET:
        time.sleep(0.2)

    if b"redirect" in request.GET:
        return 302, headers + [(b"Location", b"/common/text-plain.txt")], b""
    return 404, headers + [(b"Content-Type", b"text/plain")], b"Not found"
