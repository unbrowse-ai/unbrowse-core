#!/usr/bin/env python3
"""Live check of `credential.reference` on a fresh scratch node, driven as an agent drives it (one browse call at a time).

    verify_vault_refs_live.py [--node <debug unbrowse-node>] [--browser <agent-browser>]

1. A cookie the site sets in the node's browser is read back as `vault:session:<site>:<handle>`, never as the value.
2. That reference, passed back in an address of its own site, reaches the site as the value: httpbin's `/base64/<v>`
   decodes the value the node filled in (a literal reference is not base64, and would not decode).
3. The same reference toward another site, or over plain http, is refused before anything is sent.

Exit 0 with VERIFIED, else 1 naming what broke. Needs Chrome and the network.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
TOKEN = "SGVsbG9TZXNzaW9uVG9rZW4yMDI2"  # base64 of the text the site should decode
DECODED = "HelloSessionToken2026"
PORT = 19998


def node25() -> str | None:
    """A Node 25+ runtime whose permission model the scratch node's signing needs (as `bench_contracts.find_node25`)."""
    import glob
    probe = ('if(!process.permission||process.permission.has("child")||process.getBuiltinModule("node:sqlite"))process.exit(1);'
             'var d=function(e){process.exit(e&&e.code==="ERR_ACCESS_DENIED"?0:1)};'
             'try{require("net").connect(9,"127.0.0.1").on("error",d).on("connect",function(){process.exit(1)})}catch(e){d(e)}')
    cands = [c for c in (os.environ.get("SIGNING_PROGRAM"), shutil.which("node")) if c]
    cands += sorted(glob.glob(str(Path.home() / ".nvm/versions/node/v*/bin/node")), reverse=True) + ["/opt/homebrew/bin/node", "/usr/local/bin/node"]
    for c in dict.fromkeys(cands):
        if os.access(c, os.X_OK) and subprocess.run([c, "--permission", "--no-experimental-sqlite", "-e", probe], capture_output=True).returncode == 0:
            return c
    return None


def call(home: Path, path: str, body: dict) -> dict:
    token = (home / "token").read_text().strip()
    req = urllib.request.Request(f"http://127.0.0.1:{PORT}{path}", data=json.dumps(body).encode(), method="POST",
                                 headers={"authorization": f"Bearer {token}", "content-type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=180) as r:
            return json.loads(r.read().decode() or "{}")
    except urllib.error.HTTPError as e:
        return json.loads(e.read().decode() or "{}")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--node", default=str(Path.home() / ".cache/unbrowse-dev-target/debug/unbrowse-node"))
    ap.add_argument("--browser", default=str(Path.home() / "work/wt-top1k-fixes/unbrowse-browser/cli/target/debug/agent-browser"))
    args = ap.parse_args()
    for p in (args.node, args.browser):
        if not Path(p).is_file():
            print(f"NOT VERIFIED: no build at {p}")
            return 1
    d = Path(tempfile.mkdtemp(prefix="ubref-", dir="/tmp"))
    env = dict(os.environ, NODE=args.node, BROWSER_PROGRAM=args.browser, PORT=str(PORT))
    sign = node25()
    if not sign:
        print("NOT VERIFIED: no Node 25+ runtime for the scratch node's signing")
        return 1
    env["SIGNING_PROGRAM"] = sign
    problems: list[str] = []
    try:
        started = subprocess.run(["sh", str(ROOT / "test-banks/popular-sites/scratch-node.sh"), str(d)], cwd=ROOT, env=env,
                                 capture_output=True, text=True, timeout=240)
        if started.returncode != 0:
            print(f"NOT VERIFIED: the scratch node didn't start: {(started.stdout + started.stderr)[-400:]}")
            return 1
        opened = call(d, "/v1/browse", {"site": "httpbin.org", "do": ["open", f"https://httpbin.org/cookies/set?sid={TOKEN}"]})
        read = call(d, "/v1/browse", {"site": "httpbin.org", "do": ["get", "text", "body"]})
        page = read.get("output", "")
        if not page:
            print(f"OPEN said {str(opened)[:300]}")
            print(f"READ said {str(read)[:300]}")
        found = re.search(r"vault:session:([a-z0-9.-]+):([0-9a-f]{16})", page)
        if TOKEN in page or not found:
            problems.append(f"the cookie read back as {page[:200]!r}, not as a vault reference")
        elif found.group(1) != "httpbin.org":
            problems.append(f"the reference names {found.group(1)}, not the site that set the cookie")
        else:
            ref = found.group(0)
            print(f"HELD as {ref}")
            call(d, "/v1/browse", {"site": "httpbin.org", "do": ["open", f"https://httpbin.org/base64/{ref}"]})
            decoded = call(d, "/v1/browse", {"site": "httpbin.org", "do": ["get", "text", "body"]}).get("output", "")
            print(f"OWN SITE decoded {decoded[:60]!r}")
            if DECODED not in decoded:
                problems.append(f"passed back to its own site, the reference was not the value there: {decoded[:200]!r}")
            for where in (f"https://example.com/?s={ref}", f"http://httpbin.org/base64/{ref}"):
                said = call(d, "/v1/browse", {"site": "httpbin.org", "do": ["open", where]})
                refused = "can't go to" in str(said.get("error", ""))
                print(f"{'REFUSED' if refused else 'SENT'} {where.split('?')[0].split('/base64')[0]}: {str(said.get('error', said))[:120]}")
                if not refused:
                    problems.append(f"the reference went to {where}")
    finally:
        pid = d / "node.pid"
        if pid.is_file():
            subprocess.run(["kill", "-TERM", pid.read_text().strip()], capture_output=True)
        if not os.environ.get("KEEP_SCRATCH"):
            shutil.rmtree(d, ignore_errors=True)
        else:
            print(f"KEPT {d}")
    for p in problems:
        print(f"BROKEN {p}")
    print("VERIFIED vault references, live" if not problems else f"NOT VERIFIED: {len(problems)} broken")
    return 0 if not problems else 1


if __name__ == "__main__":
    sys.exit(main())
