#!/usr/bin/env python3
"""Execution verifier for the top-1k benchmark engine fixes (UNB-307).

Proves end-to-end on the real built binaries (no mocks):
1. Built `agent-browser` launches Chrome with `navigator.webdriver === false` by default
   (without requiring callers to manually pass `--args --disable-blink-features=AutomationControlled`).
2. Built `unbrowse-node` replays a real site whose embedded state uses dotted object keys
   (e.g. Kaspersky's Next.js `*.data.json` keys) and returns the requested component when a
   caller passes a dotted path from `fields.more` back into `POST /v1/routes/<id>/call`.
"""
from __future__ import annotations

import glob
import json
import os
import pathlib
import shutil
import socket
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[1]
VERIFY = ROOT / "skills" / "verify-unbrowse" / "scripts" / "unbrowse-verify"


def find_node25() -> str:
    probe = (
        'if(!process.permission||process.permission.has("child")||'
        'process.getBuiltinModule("node:sqlite"))process.exit(1);'
        'var d=function(e){process.exit(e&&e.code==="ERR_ACCESS_DENIED"?0:1)};'
        'try{require("net").connect(9,"127.0.0.1").on("error",d).on("connect",function(){process.exit(1)})}catch(e){d(e)}'
    )
    cands = []
    if os.environ.get("SIGNING_PROGRAM"):
        cands.append(os.environ["SIGNING_PROGRAM"])
    w = shutil.which("node")
    if w:
        cands.append(w)
    cands.extend(sorted(glob.glob(str(pathlib.Path.home() / ".nvm/versions/node/v*/bin/node")), reverse=True))
    cands.extend(["/opt/homebrew/bin/node", "/usr/local/bin/node"])
    for c in cands:
        if c and os.access(c, os.X_OK):
            r = subprocess.run([c, "--permission", "--no-experimental-sqlite", "-e", probe], capture_output=True)
            if r.returncode == 0:
                return c
    raise RuntimeError("No Node 25+ runtime found for scratch-node.sh")


def free_port(start: int = 17920) -> int:
    for p in range(start, start + 200, 2):
        ok = True
        for q in (p, p + 1):
            s = socket.socket()
            try:
                s.bind(("127.0.0.1", q))
            except OSError:
                ok = False
            finally:
                s.close()
        if ok:
            return p
    raise RuntimeError("No free port pair")


def check_agent_browser_webdriver() -> None:
    ab = ROOT / "unbrowse-browser" / "cli" / "target" / "debug" / "agent-browser"
    if not ab.exists():
        raise RuntimeError(f"Missing built agent-browser at {ab}")
    chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
    if not os.path.exists(chrome):
        chrome = shutil.which("google-chrome") or shutil.which("chromium") or ""
    tmp = tempfile.mkdtemp(prefix="vab-")
    env = {"HOME": tmp, "TMPDIR": tmp, "PATH": "/usr/bin:/bin:/usr/sbin:/sbin"}
    if chrome:
        env["AGENT_BROWSER_EXECUTABLE_PATH"] = chrome
    try:
        o = subprocess.run([str(ab), "--session", "vwd", "open", "https://example.com/"],
                           env=env, capture_output=True, text=True, timeout=45)
        if o.returncode != 0:
            raise RuntimeError(f"agent-browser open failed: {o.stdout} {o.stderr}")
        e = subprocess.run([str(ab), "--session", "vwd", "eval", "JSON.stringify({wd: navigator.webdriver})"],
                           env=env, capture_output=True, text=True, timeout=20)
        if e.returncode != 0:
            raise RuntimeError(f"agent-browser eval failed: {e.stdout} {e.stderr}")
        raw = e.stdout.strip()
        parsed = json.loads(raw)
        if isinstance(parsed, str):
            parsed = json.loads(parsed)
        print(f"AGENT_BROWSER_WEBDRIVER={parsed}", flush=True)
        if parsed.get("wd") is not False:
            raise AssertionError(f"Expected navigator.webdriver === false by default, got {parsed}")
    finally:
        subprocess.run([str(ab), "--session", "vwd", "close"], env=env, capture_output=True, timeout=15)
        shutil.rmtree(tmp, ignore_errors=True)


def check_dotted_field_replay() -> None:
    port = free_port()
    env = dict(os.environ, SIGNING_PROGRAM=find_node25())

    def run_v(*args: str, timeout: int = 120) -> dict:
        r = subprocess.run([str(VERIFY), *args], cwd=ROOT, env=env, capture_output=True, text=True, timeout=timeout)
        if r.returncode != 0:
            raise RuntimeError(f"unbrowse-verify {' '.join(args)} failed ({r.returncode}): {r.stdout}\n{r.stderr}")
        return json.loads(r.stdout)

    try:
        started = run_v("start", "--port", str(port), timeout=120)
        if not started.get("ok"):
            raise RuntimeError(f"scratch node start failed: {started}")
        do_res = run_v(
            "do", "--port", str(port),
            "--url", "https://www.kaspersky.com/",
            "--goal", "On kaspersky.com, read the main content of kaspersky.com's front page: list up to 5 of the main items it shows, with title and link.",
            timeout=180,
        )
        ev_path = do_res["evidence"]
        ev = json.loads(pathlib.Path(ev_path).read_text())
        reply = ev.get("reply") or {}
        route_id = (reply.get("route") or {}).get("id")
        if not route_id:
            raise AssertionError(f"Expected kaspersky.com to learn a route, got: {json.dumps(reply)[:400]}")
        more = ((reply.get("result") or {}).get("fields") or {}).get("more") or []
        dotted_paths = [
            f["path"] for f in more
            if isinstance(f, dict) and ".json" in str(f.get("path", ""))
        ]
        if not dotted_paths:
            raise AssertionError(f"Expected at least one dotted-key path (*.json) in fields.more, got {len(more)} entries")
        # Pick the parent component path ending in .json (the exact shape the benchmark agent requested).
        sample = dotted_paths[0]
        comp_path = sample[: sample.index(".json") + len(".json")]
        call_res = run_v(
            "api", "--port", str(port),
            "POST", f"/v1/routes/{route_id}/call",
            "--body", json.dumps({"inputs": {}, "fields": [comp_path], "browser": "never"}),
            timeout=90,
        )
        call_ev = json.loads(pathlib.Path(call_res["evidence"]).read_text())
        data = (call_ev.get("reply") or {}).get("data") or {}
        # Walk into components and check the dotted key is present!
        comps = ((((data.get("props") or {}).get("pageProps") or {}).get("inputData") or {}).get("components") or {})
        matched = [k for k in comps if comp_path.endswith(k)]
        print(f"KASPERSKY_DOTTED_REPLAY route={route_id} requested={comp_path} matched_keys={matched}", flush=True)
        if not matched:
            raise AssertionError(f"Dotted component {comp_path!r} was dropped from reply data; got component keys {list(comps.keys())[:5]}")
    finally:
        subprocess.run([str(VERIFY), "cleanup", "--port", str(port)], cwd=ROOT, env=env, capture_output=True, timeout=60)


def main() -> int:
    check_agent_browser_webdriver()
    check_dotted_field_replay()
    print("TOP1K_FIXES_EXECUTION_OK", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
