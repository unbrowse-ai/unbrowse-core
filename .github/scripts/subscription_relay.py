#!/usr/bin/env python3
"""Serve GPT-6.2 Sol requests using a dedicated OpenCode ChatGPT login.

Run on a trusted account separate from CI, behind an HTTPS ingress. The process
neither returns provider credentials nor executes code supplied by CI.
"""
from __future__ import annotations

import argparse
from contextlib import contextmanager
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import stat
import subprocess
import threading
import time


MODEL = "gpt-6.2-sol"
MAX_BODY = 16 * 1024 * 1024


class AuthorizationUnavailable(Exception):
    pass


class OpenCodeLogin:
    def __init__(self, cli: str, state: Path):
        self.cli = cli
        self.state = state
        self.lock = threading.Lock()
        self.access = ""
        self.expires = 0.0
        self.env = {
            "HOME": str(state),
            "PATH": os.environ["PATH"],
            "XDG_DATA_HOME": str(state / "data"),
            "XDG_CONFIG_HOME": str(state / "config"),
            "OPENCODE_DISABLE_PROJECT_CONFIG": "1",
        }

    def command(self, *args: str) -> bytes:
        try:
            return subprocess.check_output([self.cli, "--standalone", *args], env=self.env,
                                           cwd=self.state, stderr=subprocess.DEVNULL, timeout=90)
        except (OSError, subprocess.SubprocessError):
            raise AuthorizationUnavailable from None

    def read(self) -> None:
        try:
            entries = json.loads(self.command("auth", "export", "openai"))
            grant, = (entry["value"] for entry in entries if entry["active"] and entry["integrationID"] == "openai")
            access, expires = grant["access"], grant["expires"]
            if (grant["type"] != "oauth" or grant["methodID"] != "chatgpt-token-sharing" or
                    not grant["refresh"] or not isinstance(access, str) or not access or
                    not isinstance(expires, int)):
                raise ValueError
            self.access = access
            self.expires = expires / 1000
        except (ValueError, TypeError, KeyError):
            raise AuthorizationUnavailable from None

    def check(self) -> None:
        with self.lock:
            if not self.access:
                self.read()

    def bearer(self) -> str:
        with self.lock:
            if self.expires <= time.time():
                self.read()
            if self.expires <= time.time():
                # OpenCode owns token rotation. No other process uses this sign-in.
                self.command("run", "--archived", "-m", f"openai/{MODEL}", "Reply with OK.")
                self.read()
            if not self.access or self.expires <= time.time():
                raise AuthorizationUnavailable
            return self.access


@contextmanager
def responses(grant: str, body: bytes):
    # This is the documented Sign in with ChatGPT token-sharing endpoint.
    # https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference
    upstream = http.client.HTTPSConnection("api.openai.com", timeout=240)
    try:
        upstream.request("POST", "/v1/responses", body, headers={
            "Authorization": "Bearer " + grant, "Content-Type": "application/json",
        })
        yield upstream.getresponse()
    finally:
        upstream.close()


def model_body(raw: bytes) -> bytes:
    body = json.loads(raw)
    if (not isinstance(body, dict) or body.get("model") != MODEL or body.get("stream") is not True or
            body.get("service_tier") != "ultrafast" or not isinstance(body.get("reasoning"), dict) or
            body["reasoning"].get("effort") != "high" or body.get("background") or
            any(body.get(name) for name in ("previous_response_id", "conversation", "prompt"))):
        raise ValueError
    tools = body.get("tools", [])
    if not isinstance(tools, list) or any(not isinstance(tool, dict) or tool.get("type") != "function" for tool in tools):
        raise ValueError
    body["store"] = False
    return json.dumps(body).encode()


def create_server(address: tuple[str, int], key: str, login: OpenCodeLogin, capacity: int):
    available = threading.BoundedSemaphore(capacity)

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            # Paths, provider errors and event bodies never enter the service log.
            pass

        def setup(self):
            super().setup()
            self.connection.settimeout(20)

        def authorized(self) -> bool:
            supplied = self.headers.get("Authorization", "").encode("utf-8")
            return secrets.compare_digest(supplied, b"Bearer " + key.encode())

        def status(self, code: int, category: str | None = None) -> None:
            body = json.dumps({"error": {"message": category}}).encode() if category else b""
            self.send_response(code)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            if not self.authorized():
                self.status(401, "invalid subscription relay key")
            elif self.path != "/health":
                self.status(404)
            else:
                try:
                    login.check()
                except AuthorizationUnavailable:
                    self.status(503, "reconnect the relay's OpenCode ChatGPT account")
                else:
                    self.status(204)

        def do_POST(self):
            if not self.authorized():
                self.status(401, "invalid subscription relay key")
                return
            if self.path != "/v1/responses":
                self.status(404)
                return
            try:
                size = int(self.headers["Content-Length"])
            except (ValueError, TypeError):
                self.status(411)
                return
            if not 0 < size <= MAX_BODY:
                self.status(413)
                return
            if not available.acquire(blocking=False):
                self.status(429, "the subscription relay is at capacity")
                return
            try:
                self.infer(size)
            finally:
                available.release()

        def infer(self, size: int) -> None:
            try:
                body = model_body(self.rfile.read(size))
            except (ValueError, OSError):
                self.status(400, "expected a streaming GPT-6.2 Sol request with High reasoning and Ultrafast")
                return
            try:
                grant = login.bearer()
            except AuthorizationUnavailable:
                self.status(503, "reconnect the relay's OpenCode ChatGPT account")
                return
            started = False
            try:
                with responses(grant, body) as answer:
                    if answer.status != 200:
                        status = answer.status if answer.status in (400, 413, 429) else 502
                        self.status(status, f"ChatGPT subscription inference returned HTTP {answer.status}")
                        return
                    started = True
                    self.send_response(200)
                    self.send_header("Content-Type", "text/event-stream")
                    self.send_header("Cache-Control", "no-cache")
                    self.end_headers()
                    while chunk := answer.read1(65536):
                        self.wfile.write(chunk)
            except (OSError, http.client.HTTPException):
                if not started:
                    self.status(502, "ChatGPT subscription inference could not be reached")

    return ThreadingHTTPServer(address, Handler)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--opencode", required=True, type=Path)
    parser.add_argument("--state", required=True, type=Path)
    parser.add_argument("--key-file", required=True, type=Path)
    parser.add_argument("--port", required=True, type=int)
    parser.add_argument("--capacity", required=True, type=int)
    args = parser.parse_args()
    if args.capacity < 1 or not args.opencode.is_absolute() or not args.state.is_absolute():
        parser.error("use a positive capacity and absolute paths for OpenCode and its state")
    state = args.state.stat()
    key_file = args.key_file.stat()
    if (not stat.S_ISDIR(state.st_mode) or not stat.S_ISREG(key_file.st_mode) or
            any(info.st_uid != os.getuid() or info.st_mode & 0o077 for info in (state, key_file))):
        parser.error("the relay account must own a private state directory and key file")
    key = args.key_file.read_text().strip()
    if len(key) < 32:
        parser.error("use a randomly generated relay key")
    login = OpenCodeLogin(str(args.opencode), args.state)
    with create_server(("127.0.0.1", args.port), key, login, args.capacity) as server:
        server.serve_forever()


if __name__ == "__main__":
    main()
