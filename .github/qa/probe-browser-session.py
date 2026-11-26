"""Time the browser's two session reads while a local fixture occupies Chrome's renderer."""

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.parse import urlsplit


CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
SYSTEM_PATH = "/usr/bin:/bin:/usr/sbin:/sbin"
DEVTOOLS = """
const fs = require('node:fs');
const socket = new WebSocket(fs.readFileSync(0, 'utf8'));
const timer = setTimeout(() => process.exit(3), 10000);
socket.addEventListener('open', () => {
  socket.send(JSON.stringify({id: 1, method: 'Storage.getCookies'}));
});
socket.addEventListener('message', ({data}) => {
  const answer = JSON.parse(data);
  if (answer.id !== 1) return;
  clearTimeout(timer);
  process.exit(Array.isArray(answer.result?.cookies) ? 0 : 2);
});
socket.addEventListener('error', () => process.exit(2));
"""
RENDERER = """(() => {
  const until = performance.now() + 13000;
  while (performance.now() < until) {}
  return 'fixture-complete';
})()"""
WEDGED_RENDERER = RENDERER.replace("13000", "45000")


def session_read(door, node):
    start = time.monotonic()
    result = {"daemon": "failed", "devtools": "not reached"}
    try:
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(10)
            client.connect(str(door))
            client.sendall(b'{"id":"probe","action":"cdp_url","noLaunch":true}\n')
            with client.makefile("rb") as reply:
                message = json.loads(reply.readline(32768))
        address = message.get("data", {}).get("cdpUrl", "")
        url = urlsplit(address)
        if message.get("success") is not True or url.scheme != "ws" or url.hostname not in ("localhost", "127.0.0.1", "::1"):
            return result
        result["daemon"] = "read"
    except TimeoutError:
        result["daemon"] = "timed out"
        return result
    except (OSError, ValueError):
        return result
    finally:
        result["daemon_ms"] = round((time.monotonic() - start) * 1000)

    start = time.monotonic()
    probe = subprocess.run([node, "-e", DEVTOOLS], input=address, text=True,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=12)
    result["devtools"] = {0: "read", 3: "timed out"}.get(probe.returncode, "failed")
    result["devtools_ms"] = round((time.monotonic() - start) * 1000)
    return result


def browser_probe(browser, home, node):
    sockets = home / "s"
    sockets.mkdir()
    env = [f"PATH={SYSTEM_PATH}", f"HOME={home}", f"TMPDIR={home}",
           f"AGENT_BROWSER_SOCKET_DIR={sockets}", f"AGENT_BROWSER_EXECUTABLE_PATH={CHROME}"]
    cmd = ["/usr/bin/env", "-i", *env, str(browser), "--session", "probe",
           "--profile", str(home / "profile"), "--json"]
    quiet = {"cwd": home, "stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL, "stdin": subprocess.DEVNULL}
    busy = None
    try:
        subprocess.run([*cmd, "open", "about:blank"], check=True, timeout=45, **quiet)
        door = sockets / "probe.sock"
        idle = session_read(door, node)
        if idle["devtools"] != "read":
            return {"idle": idle}
        started = time.monotonic()
        busy = subprocess.Popen([*cmd, "eval", "--timeout", "20000", RENDERER], **quiet)
        time.sleep(2)
        if busy.poll() is not None:
            raise RuntimeError("the renderer fixture exited before it could be measured")
        during = session_read(door, node)
        busy.wait(timeout=25)
        elapsed = round((time.monotonic() - started) * 1000)
        if busy.returncode != 0 or elapsed < 12000:
            raise RuntimeError("the renderer fixture did not complete its thirteen-second workload")
        after = session_read(door, node)
        started = time.monotonic()
        expired = subprocess.run([*cmd, "eval", "--timeout", "45000", WEDGED_RENDERER], cwd=home,
                                 capture_output=True, text=True, timeout=55)
        wedge_ms = round((time.monotonic() - started) * 1000)
        return {"idle": idle, "busy": during, "after": after, "fixture_ms": elapsed,
                "renderer_eval_ms": wedge_ms,
                "page_wedged": "page_wedged" in (expired.stdout + expired.stderr),
                "after_long_eval": session_read(door, node)}
    finally:
        if busy is not None and busy.poll() is None:
            busy.terminate()
            busy.wait(timeout=5)
        subprocess.run([*cmd, "close"], check=False, timeout=30, **quiet)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("browser", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--compare-guest", action="store_true")
    parser.add_argument("--guest-home", type=Path)
    parser.add_argument("--node", default=shutil.which("node"))
    args = parser.parse_args()
    if not args.node:
        parser.error("Node.js is needed for the DevTools WebSocket check")
    if args.guest_home:
        print(json.dumps(browser_probe(args.browser.resolve(), args.guest_home, args.node)))
        return
    with tempfile.TemporaryDirectory(prefix="ub-cdp.", dir="/private/tmp") as name:
        root = Path(name)
        root.chmod(0o755)
        try:
            browser = root / "agent-browser"
            shutil.copyfile(args.browser, browser)
            browser.chmod(0o555)
            ordinary = root / "runner"
            ordinary.mkdir(mode=0o700)
            result = {"runner": browser_probe(browser, ordinary, args.node)}
            if args.compare_guest:
                guest = root / "guest"
                guest.mkdir(mode=0o700)
                subprocess.run(["/usr/bin/sudo", "-n", "/usr/sbin/chown", "nobody", str(guest)], check=True)
                script = root / "probe.py"
                shutil.copyfile(__file__, script)
                script.chmod(0o444)
                read = subprocess.check_output(
                    ["/usr/bin/sudo", "-n", "-u", "nobody", "/usr/bin/env", "-i", f"PATH={SYSTEM_PATH}",
                     sys.executable, "-I", str(script), str(browser), "--guest-home", str(guest), "--node", args.node],
                    text=True, timeout=150,
                )
                result["guest"] = json.loads(read)
            rendered = json.dumps(result, indent=2) + "\n"
            if args.out:
                args.out.write_text(rendered)
            print(rendered, end="")
        finally:
            if args.compare_guest and (root / "guest").exists():
                subprocess.run(["/usr/bin/sudo", "-n", "/usr/sbin/chown", "-R", "-P", "-h", str(os.geteuid()),
                                str(root / "guest")], check=True)


if __name__ == "__main__":
    main()
