#!/usr/bin/env python3
"""Rustsound OAuth token broker; bind to loopback behind a trusted HTTPS proxy.

No tokens, request bodies, or credentials are logged or stored by the broker.
The host operator must secure and rate-limit the public endpoint.
"""
import http.client
import json
import os
import re
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from collections import deque
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

TOKEN_URL = "https://secure.soundcloud.com/oauth/token"
MAX_BODY = 16384
MAX_RESPONSE = 65536


class InvalidRequest(ValueError):
    pass


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def make_form(payload, client_id, secret, redirect):
    if not isinstance(payload, dict):
        raise InvalidRequest()
    grant = payload.get("grant_type")
    if grant == "authorization_code":
        if set(payload) != {"grant_type", "code", "code_verifier", "redirect_uri"}:
            raise InvalidRequest()
        code, verifier = payload.get("code"), payload.get("code_verifier")
        if (not isinstance(code, str) or not 1 <= len(code) <= 4096
                or not isinstance(verifier, str) or not re.fullmatch(r"[A-Za-z0-9._~-]{43,128}", verifier)
                or payload.get("redirect_uri") != redirect):
            raise InvalidRequest()
        form = dict(grant_type=grant, code=code, code_verifier=verifier, redirect_uri=redirect)
    elif grant == "refresh_token":
        token = payload.get("refresh_token")
        if set(payload) != {"grant_type", "refresh_token"} or not isinstance(token, str) or not 1 <= len(token) <= 8192:
            raise InvalidRequest()
        form = dict(grant_type=grant, refresh_token=token)
    else:
        raise InvalidRequest()
    return urllib.parse.urlencode(dict(form, client_id=client_id, client_secret=secret)).encode()


def clean_token_response(data):
    if not isinstance(data, dict):
        raise ValueError()
    access, refresh, expiry = (data.get(key) for key in ("access_token", "refresh_token", "expires_in"))
    if not (isinstance(access, str) and 12 <= len(access) <= 4096 and isinstance(refresh, str)
            and 1 <= len(refresh) <= 8192 and type(expiry) is int and 1 <= expiry <= 86400 * 30):
        raise ValueError()
    return {"access_token": access, "refresh_token": refresh, "expires_in": expiry}


def upstream(form, opener=None):
    # Never follow a redirect with credentials or honor a process-wide HTTP proxy.
    opener = opener or urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    request = urllib.request.Request(TOKEN_URL, data=form, method="POST", headers={
        "Accept": "application/json", "Content-Type": "application/x-www-form-urlencoded"})
    try:
        with opener.open(request, timeout=20) as response:
            raw = response.read(MAX_RESPONSE + 1)
            if len(raw) > MAX_RESPONSE:
                raise ValueError()
            return 200, clean_token_response(json.loads(raw))
    except urllib.error.HTTPError as error:
        try:
            raw = error.read(MAX_RESPONSE + 1)
            body = json.loads(raw) if len(raw) <= MAX_RESPONSE else {}
            if error.code == 400 and isinstance(body, dict) and body.get("error") == "invalid_grant":
                return 400, {"error": "invalid_grant"}
        except (ValueError, OSError):
            pass
        finally:
            error.close()
        return (429 if error.code == 429 else 502), {"error": "upstream_rejected"}
    except (OSError, ValueError, http.client.HTTPException):
        return 502, {"error": "upstream_unavailable"}


class RateLimit:
    def __init__(self, maximum, seconds):
        self.maximum, self.seconds = maximum, seconds
        self.events = deque()
        self.lock = threading.Lock()

    def allow(self):
        with self.lock:
            now = time.monotonic()
            while self.events and self.events[0] <= now - self.seconds:
                self.events.popleft()
            if len(self.events) >= self.maximum:
                return False
            self.events.append(now)
            return True


def handler_factory(client_id, secret, redirect, exchange=upstream):
    limit = RateLimit(90, 60)
    active = threading.BoundedSemaphore(8)

    class Handler(BaseHTTPRequestHandler):
        server_version = "RustsoundOAuth"
        sys_version = ""

        def setup(self):
            self.request.settimeout(8)
            super().setup()

        def log_message(self, *args):
            pass

        def reply(self, status, body):
            raw = json.dumps(body, separators=(",", ":")).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("Pragma", "no-cache")
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Connection", "close")
            self.end_headers()
            try:
                self.wfile.write(raw)
            except OSError:
                pass

        def do_POST(self):
            if self.path != "/v1/token":
                return self.reply(404, {"error": "not_found"})
            if self.headers.get("Origin") is not None or self.headers.get("Transfer-Encoding") is not None:
                return self.reply(400, {"error": "invalid_request"})
            if self.headers.get_content_type() != "application/json":
                return self.reply(415, {"error": "invalid_request"})
            if not limit.allow():
                return self.reply(429, {"error": "rate_limited"})
            try:
                length = int(self.headers.get("Content-Length", "0"))
                if not 1 <= length <= MAX_BODY:
                    raise InvalidRequest()
                payload = json.loads(self.rfile.read(length))
                form = make_form(payload, client_id, secret, redirect)
            except (ValueError, OSError):
                return self.reply(400, {"error": "invalid_request"})
            if not active.acquire(blocking=False):
                return self.reply(429, {"error": "rate_limited"})
            try:
                status, result = exchange(form)
            finally:
                active.release()
            return self.reply(status, result)

        def do_GET(self):
            self.reply(404, {"error": "not_found"})

    return Handler


def main():
    client_id = os.environ.get("RUSTSOUND_SC_CLIENT_ID", "")
    secret = os.environ.get("RUSTSOUND_SC_CLIENT_SECRET", "")
    redirect = os.environ.get("RUSTSOUND_OAUTH_REDIRECT", "")
    if not re.fullmatch(r"[A-Za-z0-9_-]{1,128}", client_id) or not secret or not re.fullmatch(r"http://127\.0\.0\.1:[0-9]{1,5}/oauth/callback", redirect):
        raise SystemExit("Configure client ID, secret and registered loopback URI via environment")
    try:
        port = urllib.parse.urlsplit(redirect).port
        broker_port = int(os.environ.get("RUSTSOUND_BROKER_PORT", "8787"))
    except ValueError:
        raise SystemExit("Invalid port number")
    if not port or port == 80 or not (1 <= broker_port <= 65535):
        raise SystemExit("Choose a valid non-default loopback port")
    server = ThreadingHTTPServer(("127.0.0.1", broker_port), handler_factory(client_id, secret, redirect))
    print("Rustsound OAuth broker listening on loopback; configure HTTPS reverse proxy.", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
