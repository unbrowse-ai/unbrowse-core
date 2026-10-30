"""The fixture shop the nodes share a route to, as the five-node test's shop (unbrowse-node/app/src/share.rs `shop`).

`GET /api/items?q=` answers every search with one item, and `POST /api/cart?q=` adds it to the caller's cart (the
route that writes), as does `POST /api/lookup?q=` (a write behind a search's name). Each remembers the request line and the cookie that came with it, so the workload can tell which
node called and under whose session. `GET /_seen` gives what it remembers (no route calls it). `GET /` is the page
the routes were learned from.

Nothing else: it stands in for a website, and the nodes reach it at a public-looking name (a network alias), because a
route's site is a registrable domain, never an address.
"""

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

PORT = 8080
SEEN = []
LOCK = threading.Lock()


class Shop(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        print("site:", fmt % args, flush=True)

    def answer(self, status, body, kind="application/json"):
        data = body.encode()
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(data)))
        self.send_header("connection", "close")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        path = urlsplit(self.path).path
        if path == "/api/items":
            with LOCK:
                SEEN.append({"line": self.requestline, "cookie": self.headers.get("cookie", ""), "from": self.client_address[0]})
            self.answer(200, json.dumps({"items": [{"id": 1, "name": "desk lamp"}]}))
        elif path == "/_seen":
            with LOCK:
                self.answer(200, json.dumps(SEEN))
        elif path == "/":
            self.answer(200, "<!doctype html><title>Shop</title><form action=/><input name=q></form>", "text/html")
        else:
            self.answer(404, json.dumps({"error": "not found"}))

    def do_POST(self):
        size = int(self.headers.get("content-length") or 0)
        if size:
            self.rfile.read(size)
        path = urlsplit(self.path).path
        if path in ("/api/cart", "/api/lookup"):
            with LOCK:
                SEEN.append({"line": self.requestline, "cookie": self.headers.get("cookie", ""), "from": self.client_address[0]})
            key = "cart" if path == "/api/cart" else "items"
            self.answer(200, json.dumps({key: [{"id": 1, "name": "desk lamp"}]}))
        else:
            self.answer(404, json.dumps({"error": "not found"}))


if __name__ == "__main__":
    print(f"site: the shop answers on :{PORT}", flush=True)
    ThreadingHTTPServer(("0.0.0.0", PORT), Shop).serve_forever()
