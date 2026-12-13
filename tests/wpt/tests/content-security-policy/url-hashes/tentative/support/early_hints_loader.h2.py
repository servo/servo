import os


def handle_headers(frame, request, response):
    # Send an Early Hints response which preloads the URL string of the
    # script_url parameter, with the policy of the policy parameter.
    script_url = request.GET.first(b"script_url").decode()
    early_hints = [
        (b":status", b"103"),
        (b"link", "<{}>; rel=preload; as=script".format(script_url)),
        (b"content-security-policy", request.GET.first(b"policy").decode()),
    ]
    response.writer.write_raw_header_frame(headers=early_hints,
                                           end_headers=True)

    # The final response allows the script by 'self'.
    response.status = 200
    response.headers["content-type"] = "text/html"
    response.headers["content-security-policy"] = \
        "script-src 'nonce-forinlinescript' 'self'"
    response.write_status_headers()


def main(request, response):
    current_dir = os.path.dirname(os.path.realpath(__file__))
    with open(os.path.join(current_dir, "early_hints.html"), "r") as f:
        response.writer.write_data(item=f.read(), last=True)
