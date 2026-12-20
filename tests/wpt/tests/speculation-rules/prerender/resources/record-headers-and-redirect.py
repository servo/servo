import hashlib
import json

from wptserve.utils import isomorphic_decode


def main(request, response):
  """Records speculation-related request headers under `key`, then redirects
  to `location`.

  With `retrieve`, returns the previously recorded headers as JSON instead.
  """
  key = request.GET.first(b'key')
  test_id = hashlib.md5(key).hexdigest()

  if b'retrieve' in request.GET:
    recorded_headers = request.server.stash.take(test_id)
    if recorded_headers is None:
      return (204, [], b'')
    return (200, [(b'Content-Type', b'application/json')], recorded_headers)

  headers = {}
  for name in (b'sec-purpose', b'sec-speculation-tags', b'purpose'):
    value = request.headers.get(name)
    if value is not None:
      headers[isomorphic_decode(name)] = isomorphic_decode(value)
  request.server.stash.put(test_id, json.dumps(headers))

  response.status = 302
  response.headers.set(b'Location', request.GET.first(b'location'))
  response.headers.set(b'Cache-Control', b'no-cache, no-store, must-revalidate')
