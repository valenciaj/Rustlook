#!/usr/bin/env python3
"""Fake OAuth 2.0 introspection (RFC 7662) for the test Dovecot.

Listens on 127.0.0.1:1980. The token "token-valido" belongs to ana@example.com;
any other is inactive.
"""
import json
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs

VALID = {"token-valido": "ana@example.com"}


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0))).decode()
        token = parse_qs(body).get("token", [""])[0]
        if not token:
            auth = self.headers.get("Authorization", "")
            token = auth.removeprefix("Bearer ").strip()
        email = VALID.get(token)
        data = {"active": "true", "email": email} if email else {"active": "false"}
        out = json.dumps(data).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

    do_GET = do_POST

    def log_message(self, *a):
        pass


HTTPServer(("127.0.0.1", 1980), Handler).serve_forever()
