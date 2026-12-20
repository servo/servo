import json
import time


def main(request, response):
    action = request.GET.first(b"action", b"script")

    if action == b"release":
        rel_key = request.GET[b"relKey"]
        with request.server.stash.lock:
            request.server.stash.take(rel_key)
            request.server.stash.put(rel_key, True)
        return (
            [(b"Content-Type", b"text/plain"), (b"Cache-Control", b"no-store")],
            b"released",
        )

    if action == b"poll_requested":
        req_key = request.GET[b"reqKey"]
        with request.server.stash.lock:
            val = request.server.stash.take(req_key)
            if val is not None:
                request.server.stash.put(req_key, val)
        if val is not None:
            return (
                [
                    (b"Content-Type", b"text/plain"),
                    (b"Cache-Control", b"no-store"),
                ],
                b"requested",
            )
        return (
            [(b"Content-Type", b"text/plain"), (b"Cache-Control", b"no-store")],
            b"pending",
        )

    req_key = request.GET.first(b"reqKey", None)
    rel_key = request.GET.first(b"relKey", None)

    if req_key is not None:
        with request.server.stash.lock:
            request.server.stash.take(req_key)
            request.server.stash.put(req_key, True)

    if rel_key is not None:
        released = False
        deadline = time.monotonic() + 60.0
        while time.monotonic() < deadline:
            with request.server.stash.lock:
                released = request.server.stash.take(rel_key) is not None
            if released:
                break
            time.sleep(0.025)
        if not released:
            return (
                504,
                [
                    (b"Content-Type", b"text/plain"),
                    (b"Cache-Control", b"no-store"),
                ],
                b"timed out waiting for release",
            )

    bc_name_js = json.dumps(request.GET.first(b"bcName", b"").decode("utf-8"))
    lock_name_js = json.dumps(
        request.GET.first(b"lockName", b"").decode("utf-8")
    )
    tag_js = json.dumps(request.GET.first(b"tag", b"loaded").decode("utf-8"))

    # Build a self-contained worker script that optionally broadcasts on load,
    # optionally acquires a lock, and echoes queued/subsequent messages.
    body = f"""
const EARLY_LOG = [];
let count = 0;

if ({bc_name_js}) {{
  const bc = new BroadcastChannel({bc_name_js});
  bc.postMessage({{event: 'started', tag: {tag_js}, time: Date.now()}});
  bc.close();
}}

if ({lock_name_js} && navigator.locks) {{
  navigator.locks.request({lock_name_js}, {{mode: 'shared'}}, () => {{
    return new Promise(() => {{}});
  }});
}}

self.onmessage = (event) => {{
  const msg = event.data;
  if (msg && msg.cmd === 'early') {{
    EARLY_LOG.push(msg.value);
    return;
  }}
  if (msg && msg.cmd === 'attach-port') {{
    const [directPort] = event.ports;
    directPort.onmessage = (pe) => {{
      directPort.postMessage({{echo: pe.data, count: ++count}});
    }};
    directPort.postMessage({{ready: true, earlyLog: EARLY_LOG.slice()}});
    return;
  }}
  self.postMessage({{tag: {tag_js}, count: ++count, echo: msg, earlyLog: EARLY_LOG.slice()}});
}};
""".encode("utf-8")

    return (
        [(b"Content-Type", b"text/javascript"), (b"Cache-Control", b"no-store")],
        body,
    )
