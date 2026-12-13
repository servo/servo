import base64
import json
import re
import time

from cryptography.hazmat.primitives.asymmetric import ed25519

ISSUER_SEED = b"01234567890123456789012345678901"
ERROR_KEY = "f81d4fae-7dec-11d0-a765-00a0c91e6bf6"


def b64url(data):
    if isinstance(data, str):
        data = data.encode("utf-8")
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def extract_client_key(sig_key_header):
    # Parses structured header: sig=hwk;kty="...";...
    if not sig_key_header:
        return {"kty": "OKP", "crv": "Ed25519", "x": "dummy_client_key"}

    header_str = sig_key_header.decode("utf-8") if isinstance(
        sig_key_header, bytes) else sig_key_header
    params = {}
    for match in re.finditer(r'([a-zA-Z0-9_-]+)="([^"]*)"', header_str):
        params[match.group(1)] = match.group(2)

    kty = params.get("kty", "OKP")
    if kty == "RSA":
        jwk = {"kty": "RSA", "n": params.get("n", ""), "e": params.get("e", "")}
    elif kty == "EC":
        jwk = {
            "kty": "EC",
            "crv": params.get("crv", "P-256"),
            "x": params.get("x", ""),
            "y": params.get("y", ""),
        }
    elif kty == "AKP":
        jwk = {
            "kty": "AKP",
            "alg": params.get("alg", ""),
            "pub": params.get("pub", ""),
        }
    else:
        jwk = {
            "kty": kty,
            "crv": params.get("crv", "Ed25519"),
            "x": params.get("x", "dummy_client_key"),
        }
    if "alg" in params:
        jwk["alg"] = params["alg"]
    return jwk


def main(request, response):
    response.headers.set(b"Content-Type", b"application/json")
    origin = request.headers.get(b"Origin", b"*")
    response.headers.set(b"Access-Control-Allow-Origin", origin)
    response.headers.set(b"Access-Control-Allow-Credentials", b"true")

    if request.method in ("GET", b"GET"):
        if b"set_error" in request.GET:
            err = request.GET.first(b"set_error")
            request.server.stash.take(ERROR_KEY, "/fedcm/support/delegation-issuance.py")
            request.server.stash.put(ERROR_KEY, err, "/fedcm/support/delegation-issuance.py")
            return (200, [], "OK")
        if b"clear_error" in request.GET:
            request.server.stash.take(ERROR_KEY, "/fedcm/support/delegation-issuance.py")
            return (200, [], "OK")
        if b"error" in request.GET and request.GET.first(b"error") == b"500":
            return (500, [], "Internal Server Error")

    error = request.server.stash.take(ERROR_KEY, "/fedcm/support/delegation-issuance.py")
    if error in (b"500", "500") or (b"error" in request.GET and request.GET.first(b"error") == b"500"):
        return (500, [], "Internal Server Error")

    try:
        priv = ed25519.Ed25519PrivateKey.from_private_bytes(ISSUER_SEED)

        sig_key_header = request.headers.get(b"Signature-Key")
        client_jwk = extract_client_key(sig_key_header)

        # The issuer identifier carries no port, whichever port this request
        # happened to arrive on.
        issuer = f"https://{request.url_parts.hostname}"

        email = "john_doe@idp.example"
        try:
            body = json.loads(request.body)
            if "email" in body:
                email = body["email"]
        except Exception:
            pass

        header = {"alg": "EdDSA", "kid": "test_kid", "typ": "evt+jwt"}
        payload = {
            "iss": issuer,
            "email": email,
            "email_verified": True,
            "iat": int(time.time()),
            "cnf": {
                "jwk": client_jwk
            }
        }

        signing_input = f"{b64url(json.dumps(header))}.{b64url(json.dumps(payload))}".encode(
            "ascii")
        sig = priv.sign(signing_input)
        sd_jwt = f"{signing_input.decode('ascii')}.{b64url(sig)}~"

        return json.dumps({"issuance_token": sd_jwt})
    except Exception:
        return (500, [], "Internal Server Error")
