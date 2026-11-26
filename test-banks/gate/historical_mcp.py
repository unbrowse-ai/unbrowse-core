"""Expose the historical scratch node's loopback HTTP MCP over stdio."""

import http.client
import json
import os
import sys
from threading import Lock, Thread
from urllib.parse import urlsplit


def forward(url, headers, line, message, output_lock):
    conn = http.client.HTTPConnection(url.hostname, url.port, timeout=330)
    session = None
    problem = None
    try:
        conn.request("POST", "/mcp", body=line.encode(), headers=headers)
        response = conn.getresponse()
        body = response.read()
        if "id" not in message:
            return response.getheader("mcp-session-id")
        if response.status == 200:
            answer = json.loads(body)
            session = response.getheader("mcp-session-id")
        else:
            problem = f"HTTP {response.status}"
    except (OSError, http.client.HTTPException):
        problem = "historical MCP transport failed"
    except ValueError:
        problem = "historical MCP returned invalid JSON"
    finally:
        conn.close()
    if "id" in message:
        if problem:
            answer = {"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32001, "message": problem}}
        with output_lock:
            print(json.dumps(answer), flush=True)
    return session


def main():
    url = urlsplit(os.environ["UNBROWSE_NODE"])
    if url.scheme != "http" or url.hostname != "127.0.0.1" or url.port is None:
        raise SystemExit("historical MCP must name a loopback scratch node")
    headers = {
        "Authorization": "Bearer " + os.environ["UNBROWSE_AGENT_TOKEN"],
        "Content-Type": "application/json",
    }
    output_lock = Lock()
    workers = []
    try:
        for line in sys.stdin:
            message = json.loads(line)
            if message.get("method") in ("initialize", "notifications/initialized"):
                if session := forward(url, headers, line, message, output_lock):
                    headers["Mcp-Session-Id"] = session
            else:
                worker = Thread(target=forward, args=(url, headers.copy(), line, message, output_lock))
                worker.start()
                workers.append(worker)
    finally:
        for worker in workers:
            worker.join()


if __name__ == "__main__":
    main()
