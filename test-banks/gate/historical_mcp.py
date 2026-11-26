"""Expose the historical scratch node's loopback HTTP MCP over stdio."""

import http.client
import json
import os
import sys
from urllib.parse import urlsplit


def main():
    url = urlsplit(os.environ["UNBROWSE_NODE"])
    if url.scheme != "http" or url.hostname != "127.0.0.1" or url.port is None:
        raise SystemExit("historical MCP must name a loopback scratch node")
    headers = {
        "Authorization": "Bearer " + os.environ["UNBROWSE_AGENT_TOKEN"],
        "Content-Type": "application/json",
    }
    for line in sys.stdin:
        message = json.loads(line)
        conn = http.client.HTTPConnection(url.hostname, url.port, timeout=330)
        try:
            conn.request("POST", "/mcp", body=line.encode(), headers=headers)
            response = conn.getresponse()
            if session := response.getheader("mcp-session-id"):
                headers["Mcp-Session-Id"] = session
            body = response.read()
            if "id" in message:
                if response.status != 200:
                    print(json.dumps({"jsonrpc": "2.0", "id": message["id"],
                                      "error": {"code": -32001, "message": f"HTTP {response.status}"}}), flush=True)
                else:
                    print(json.dumps(json.loads(body)), flush=True)
        finally:
            conn.close()


if __name__ == "__main__":
    main()
