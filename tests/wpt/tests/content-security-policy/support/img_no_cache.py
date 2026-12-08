import os


def main(request, response):
    # Per-id request counter kept in the (server-wide) stash so the test can
    # confirm the image was actually fetched the expected number of times.
    # `id` must be a UUID: the stash validates keys as such.
    key = request.GET.first(b"id")
    is_report = b"report" in request.GET

    with request.server.stash.lock:
        count = request.server.stash.take(key=key) or 0
        if not is_report:
            count += 1
        request.server.stash.put(key=key, value=count)

    if is_report:
        response.headers.set(b"Content-Type", b"text/plain")
        response.headers.set(b"Cache-Control", b"no-store")
        return str(count).encode("ascii")

    # A document that reuses this image from another document's list of
    # available images has the entry's ignore higher-layer caching flag unset,
    # so no-cache makes that load revalidate over the network - the load the
    # test checks, which must report its violation exactly once.
    response.headers.set(b"Content-Type", b"image/png")
    response.headers.set(b"Cache-Control", b"no-cache")
    with open(os.path.join(request.doc_root, "images", "blue.png"), "rb") as f:
        return f.read()
