"""Expose the historical scratch node's loopback HTTP MCP over stdio."""

import http.client
import json
from math import isfinite
import os
import sys
from threading import Lock, Thread
from urllib.parse import urlsplit


def send(output_lock, reply):
    with output_lock:
        print(json.dumps(reply), flush=True)


def reject_constant(value):
    raise ValueError(f"{value} is not a JSON value")


def valid_request(message):
    if not isinstance(message, dict) or message.get("jsonrpc") != "2.0":
        return False
    if not isinstance(message.get("method"), str):
        return False
    if "params" in message and not isinstance(message["params"], (dict, list)):
        return False
    request_id = message.get("id")
    return (request_id is None or type(request_id) in (str, int)
            or (type(request_id) is float and isfinite(request_id)))


def forward(url, headers, line, message, output_lock):
    wants_reply = "id" in message
    conn = http.client.HTTPConnection(url.hostname, url.port, timeout=330 if wants_reply else 2)
    session = None
    problem = None
    try:
        conn.request("POST", "/mcp", body=line.encode(), headers=headers)
        # Only initialize provides the session ID. Notifications have no MCP reply.
        if not wants_reply:
            return None
        response = conn.getresponse()
        body = response.read()
        if response.status == 200:
            answer = json.loads(body)
            if not isinstance(answer, dict):
                raise ValueError("MCP reply is not an object")
            session = response.getheader("mcp-session-id")
        else:
            problem = f"HTTP {response.status}"
    except (OSError, http.client.HTTPException):
        problem = "historical MCP transport failed"
    except (ValueError, RecursionError):
        problem = "historical MCP returned an invalid JSON response"
    finally:
        conn.close()
    if wants_reply:
        if problem:
            answer = {"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32001, "message": problem}}
        send(output_lock, answer)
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
            if not line.strip():
                continue
            try:
                message = json.loads(line, parse_constant=reject_constant)
            except (ValueError, RecursionError):
                send(output_lock, {"jsonrpc": "2.0", "id": None, "error": {"code": -32700, "message": "not JSON"}})
                continue
            if not valid_request(message):
                send(output_lock, {"jsonrpc": "2.0", "id": None, "error": {"code": -32600, "message": "invalid JSON-RPC request"}})
                continue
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
