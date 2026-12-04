#!/usr/bin/env python3
"""A stand-in for an ntfy server: takes JSON publishes and appends each, with its Authorization header, to a file as
one line of JSON.

    ntfy.py <port> <file>

Only the standard library."""

import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        try:
            message = json.loads(body)
        except ValueError:
            self.send_response(400)
            self.end_headers()
            return
        message["authorization"] = self.headers.get("Authorization")
        message["path"] = self.path
        with open(sys.argv[2], "a", encoding="utf-8") as out:
            out.write(json.dumps(message) + "\n")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"{}")

    def log_message(self, *args):
        pass


ThreadingHTTPServer(("0.0.0.0", int(sys.argv[1])), Handler).serve_forever()
