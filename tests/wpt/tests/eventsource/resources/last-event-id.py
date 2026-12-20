def main(request, response):
  response.headers.set(b"Content-Type", b"text/event-stream")

  last_event_id = request.headers.get(b"Last-Event-ID")
  if b"reset" in request.GET and last_event_id is not None:
    return b"id:\ndata: " + last_event_id + b"\n\n"
  if last_event_id:
    return b"data: " + last_event_id + b"\n\n"
  else:
    idvalue = request.GET.first(b"idvalue", u"\u2026".encode("utf-8"))
    return b"id: " + idvalue + b"\nretry: 200\ndata: hello\n\n"
