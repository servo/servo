"""Redirects through optional intermediate origins to a target with a secret.

Query parameters:
- `target`: The final URL to redirect to. On the final redirect, the server
  appends `secret=redirect-target-secret` to its query string (before any
  fragment). Because that secret never appears in the initial URL or any
  intermediate hop, tests can verify that no report discloses the redirect
  target.
- `hops`: Optional comma-separated list of intermediate origins to redirect
  through before redirecting to `target`.
"""

from urllib.parse import urlencode, urlsplit, urlunsplit

from wptserve.utils import isomorphic_decode

REDIRECT_TARGET_SECRET = u"redirect-target-secret"


def main(request, response):
    target = isomorphic_decode(request.GET.first(b"target"))
    hops_param = isomorphic_decode(request.GET.first(b"hops", b""))
    hops = [h for h in hops_param.split(u",") if h]

    if hops:
        params = {u"target": target}
        if len(hops) > 1:
            params[u"hops"] = u",".join(hops[1:])
        location = u"%s%s?%s" % (
            hops[0].rstrip(u"/"), isomorphic_decode(request.url_parts.path),
            urlencode(params, encoding="iso-8859-1"))
    else:
        parts = urlsplit(target)
        query = (
            u"%s&secret=%s" % (parts.query, REDIRECT_TARGET_SECRET)
            if parts.query else u"secret=%s" % REDIRECT_TARGET_SECRET)
        location = urlunsplit(
            (parts.scheme, parts.netloc, parts.path, query, parts.fragment))

    response.status = 302
    response.headers.set(b"Location", location)
    response.headers.set(b"Cache-Control", b"no-store")
    return b""
