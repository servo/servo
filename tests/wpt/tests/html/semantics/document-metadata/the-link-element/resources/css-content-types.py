def main(request, response):
    response.add_required_headers = False
    values = request.GET.get_list(b"value")
    if b"single_header" in request.GET:
        values = [b", ".join(values)]
    for value in values:
        response.writer.write_header(b"Content-Type", value)
    response.writer.write_content(u"#target { color: rgb(0, 128, 0) }")
