#!/usr/bin/env python3
"""Webhook echo and scripted page/fixture server for end-to-end tests (#147, #148).

Standard library only, so it runs in a stock python image:

    python3 -I scripts/webhook-echo.py --port 8090

Routes:
    GET    /healthz          200 "ok"
    GET    /requests         JSON list of recorded requests, oldest first
    DELETE /requests         forget recorded requests
    PUT    /page/<name>      store the request body as a page
    GET    /page/<name>      serve a stored page as text/html (404 if unknown)
    PUT    /fixture/<name>   store body + Content-Type (default text/html; charset=utf-8)
    GET    /fixture/<name>   serve a stored fixture (404 if unknown)
    DELETE /fixture/<name>   delete a stored fixture
    DELETE /fixtures         clear all stored fixtures
    any other request        recorded, answered 200 {"ok": true}

A recorded request is {"method", "path", "headers", "body"}; body is the raw
body decoded as UTF-8 (invalid bytes replaced). Test use only: no auth, kept
in memory, capped at MAX_REQUESTS requests / MAX_FIXTURES fixtures of MAX_BODY
bytes each.
"""

import argparse
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MAX_REQUESTS = 1000
MAX_FIXTURES = 64
MAX_BODY = 1024 * 1024
DEFAULT_FIXTURE_CONTENT_TYPE = "text/html; charset=utf-8"

_lock = threading.Lock()
_requests = []
_pages = {}
_fixtures = {}


class Handler(BaseHTTPRequestHandler):
    server_version = "lookout-webhook-echo"

    def _body(self):
        length = int(self.headers.get("Content-Length") or 0)
        if length > MAX_BODY:
            self._send(413, "text/plain", b"body too large\n")
            return None
        return self.rfile.read(length) if length else b""

    def _send(self, status, content_type, payload):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(payload)

    def _json(self, status, value):
        self._send(status, "application/json", json.dumps(value).encode())

    def _record(self):
        body = self._body()
        if body is None:
            return
        entry = {
            "method": self.command,
            "path": self.path,
            "headers": {k.lower(): v for k, v in self.headers.items()},
            "body": body.decode("utf-8", "replace"),
        }
        with _lock:
            _requests.append(entry)
            del _requests[:-MAX_REQUESTS]
        self._json(200, {"ok": True})

    def do_GET(self):  # noqa: N802 (http.server naming)
        if self.path == "/healthz":
            self._send(200, "text/plain", b"ok\n")
        elif self.path == "/requests":
            with _lock:
                snapshot = list(_requests)
            self._json(200, snapshot)
        elif self.path.startswith("/page/"):
            with _lock:
                page = _pages.get(self.path[len("/page/"):])
            if page is None:
                self._send(404, "text/plain", b"no such page\n")
            else:
                self._send(200, "text/html; charset=utf-8", page)
        elif self.path.startswith("/fixture/"):
            name = self.path[len("/fixture/"):]
            with _lock:
                fixture = _fixtures.get(name)
            if fixture is None:
                self._send(404, "text/plain", b"no such fixture\n")
            else:
                body, content_type = fixture
                self._send(200, content_type, body)
        else:
            self._record()

    do_HEAD = do_GET

    def do_DELETE(self):  # noqa: N802
        if self.path == "/requests":
            with _lock:
                _requests.clear()
            self._json(200, {"ok": True})
        elif self.path == "/fixtures":
            with _lock:
                _fixtures.clear()
            self._json(200, {"ok": True})
        elif self.path.startswith("/fixture/"):
            name = self.path[len("/fixture/"):]
            with _lock:
                _fixtures.pop(name, None)
            self._json(200, {"ok": True})
        else:
            self._record()

    def do_PUT(self):  # noqa: N802
        if self.path.startswith("/page/"):
            body = self._body()
            if body is None:
                return
            with _lock:
                _pages[self.path[len("/page/"):]] = body
            self._json(200, {"ok": True})
        elif self.path.startswith("/fixture/"):
            name = self.path[len("/fixture/"):]
            if not name:
                self._send(400, "text/plain", b"fixture name required\n")
                return
            body = self._body()
            if body is None:
                return
            content_type = self.headers.get("Content-Type") or DEFAULT_FIXTURE_CONTENT_TYPE
            with _lock:
                if name not in _fixtures and len(_fixtures) >= MAX_FIXTURES:
                    _fixtures.pop(next(iter(_fixtures)))
                _fixtures[name] = (body, content_type)
            self._json(200, {"ok": True})
        else:
            self._record()

    def do_POST(self):  # noqa: N802
        self._record()

    do_PATCH = do_POST

    def log_message(self, fmt, *args):
        print(f"{self.address_string()} {fmt % args}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--host", default="0.0.0.0")
    parser.add_argument("--port", type=int, default=8090)
    args = parser.parse_args()
    server = ThreadingHTTPServer((args.host, args.port), Handler)
    print(f"webhook-echo listening on {args.host}:{args.port}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
