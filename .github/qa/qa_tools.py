#!/usr/bin/env python3
"""The terminal and the window for Claude QA, as an MCP server on stdio (UNB-235).

Claude QA has no shell: it reads pages anyone can write, and a shell would hand it the runner. To walk the journeys a
person walks in a terminal and in the window, it gets two tools here instead, each one call at a time:

  terminal  runs one of the product's own commands (unb, unbrowse-node, or the npm package's unbrowse) with the words
            given, no shell, and only the commands on the list below: what an owner or an agent types, never a
            command that prints a key or reads a file outside the fixtures. It answers with what the command printed
            and its exit code, and pictures the terminal.
  window    opens the node's window on this node, pictures the screen (now, or a few seconds later while another tool
            waits), presses a screen's shortcut, and closes it.

Every call leaves a picture in <QA_SHOTS>/steps/ and a line in <QA_SHOTS>/steps/steps.jsonl, so the report has a
picture per step without the agent spending a turn on it. Commands run with a bare environment: the node's address,
its home, the agent's token and the path; nothing else this process holds (the model's credential is in it) reaches
them. Anything shaped like a key is scrubbed from what comes back.

Environment (set in the MCP config the workflow writes): QA_PROGRAMS (folder with unbrowse-node and unb), QA_NPM_CLI
(the packed npm package's dist/cli.js), QA_WINDOW (the window program), QA_SHOTS, QA_WORK (a folder the agent may
write to), QA_FIXTURES, QA_CHROME, UNBROWSE_HOME, UNBROWSE_NODE, UNBROWSE_AGENT_TOKEN, DISPLAY (Linux).
Standard library only; run with python3 -I.
"""

import json
import os
import platform
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path

ENV = os.environ
SHOTS = Path(ENV.get("QA_SHOTS", "qa-shots")) / "steps"
WORK = Path(ENV.get("QA_WORK", "qa-work"))
FIXTURES = Path(ENV.get("QA_FIXTURES", Path(__file__).resolve().parent / "fixtures"))
PNG = b"\x89PNG\r\n\x1a\n"
LOCK = threading.Lock()
STATE = {"seq": 0, "window": None}

# What QA's terminal runs: program -> {command: rule}. A rule is a function of the words after the command that says
# what is wrong with them, or None. Anything not here is refused, naming what is.
NONE = lambda rest: None if not rest else "takes no more words here"  # noqa: E731
ANY = lambda rest: None  # noqa: E731


def _under(base):
    def rule(path):
        try:
            real = Path(path).resolve()
        except (OSError, RuntimeError):
            return f"{path} isn't a path"
        return None if real == base.resolve() or base.resolve() in real.parents else f"{path} is outside {base}"
    return rule


def _vault(rest):
    if rest[:1] == ["list"] and len(rest) == 1:
        return None
    if rest[:1] == ["add"] and len(rest) == 4 and rest[3] == "--stored":
        return None
    if rest[:1] == ["remove"] and len(rest) == 3:
        return None
    return "vault takes list, add <site> <account> --stored (the password on stdin) or remove <site> <account> here"


def _session(rest):
    if rest == ["list"]:
        return None
    if rest[:1] == ["forget"] and len(rest) == 2:
        return None
    if rest[:1] == ["import"] and len(rest) == 4 and rest[2] == "--from":
        return _under(FIXTURES)(rest[3])
    return "session takes list, import <host> --from <a file in .github/qa/fixtures> or forget <host> here"


def _agent(rest):
    if rest[:1] == ["new"] and 2 <= len(rest) <= 4 and not rest[1].startswith("-"):
        return None
    return "agent takes new <name> [daily limit] [days] here (agent token prints a key, so QA's terminal doesn't run it)"


def _skill(rest):
    return "skill takes one folder, under the QA work folder" if len(rest) != 1 else _under(WORK)(rest[0])


def _dry(rest):
    return None if "--dry-run" in rest and all(w in ("--dry-run",) or w.isdigit() for w in rest) else "connect runs only with --dry-run here"


ALLOWED = {
    "unb": {**{c: ANY for c in ("whoami", "logins", "search", "inspect", "do", "call", "judge", "report", "walk", "open", "observe")}, "connect": _dry},
    "unbrowse-node": {
        "help": NONE, "--help": NONE, "-h": NONE, "vault": _vault, "session": _session, "agent": _agent,
        "browser": lambda r: None if r in ([], ["status"], ["status", "--json"], ["--json"]) else "browser takes status [--json] here",
        "network": NONE, "telemetry": NONE, "reports": NONE,
        "terms": lambda r: None if r in ([], ["show"]) else "terms takes show here",
        "share": lambda r: None if r in ([], ["status"]) else "share takes status here",
        "update": lambda r: None if r in ([], ["channel"]) else "update takes channel here",
    },
    "unbrowse": {"where": NONE, "help": NONE, "--help": NONE, "-h": NONE, "skill": _skill, "connect": _dry, "whoami": NONE,
                 "vault": lambda r: None if r == ["list"] else "vault takes list here", "session": lambda r: None if r == ["list"] else "session takes list here"},
}  # fmt: skip


def secrets():
    """Values that must never leave in a reply: the agent's token and the owner's."""
    found = [ENV.get("UNBROWSE_AGENT_TOKEN", "")]
    home = ENV.get("UNBROWSE_HOME")
    for name in ("owner.token", "token"):
        try:
            found.append((Path(home) / name).read_text().strip() if home else "")
        except OSError:
            pass
    return [s for s in found if len(s) >= 8]


def scrub(text):
    for s in secrets():
        text = text.replace(s, "[redacted]")
    text = re.sub(r"\bunb_[A-Za-z0-9_.-]+", "[redacted]", text)
    text = re.sub(r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})", "[redacted]", text)
    return re.sub(r"\bsk-ant-[A-Za-z0-9_-]+", "[redacted]", text)


def refused(program, args):
    if program not in ALLOWED:
        return f"QA's terminal runs unb, unbrowse-node and unbrowse, not {program!r}"
    if not isinstance(args, list) or not all(isinstance(a, str) and "\0" not in a and len(a) < 4000 for a in args) or len(args) > 40:
        return "args is a list of words (strings)"
    if not args:
        return f"say which {program} command"
    rule = ALLOWED[program].get(args[0])
    if rule is None:
        return f"QA's terminal doesn't run `{program} {args[0]}`; it runs: {', '.join(sorted(ALLOWED[program]))}"
    return rule(args[1:])


def command_of(program, args):
    if program == "unbrowse":
        cli = ENV.get("QA_NPM_CLI")
        if not cli:
            return None, "the npm package isn't packed on this runner (QA_NPM_CLI is unset)"
        return [shutil.which("node") or "node", cli, *args], None
    path = Path(ENV.get("QA_PROGRAMS", ".")) / program
    if not path.is_file():
        return None, f"{path} isn't built"
    return [str(path), *args], None


def child_env():
    home = WORK / "home"
    home.mkdir(parents=True, exist_ok=True)
    env = {"PATH": ENV.get("PATH", "/usr/bin:/bin"), "HOME": str(home), "LANG": "C.UTF-8"}
    for name in ("UNBROWSE_HOME", "UNBROWSE_NODE", "UNBROWSE_AGENT_TOKEN"):
        if ENV.get(name):
            env[name] = ENV[name]
    if ENV.get("QA_PROGRAMS"):
        env["UNBROWSE_BIN"] = ENV["QA_PROGRAMS"]
    return env


def step_file(label):
    with LOCK:
        STATE["seq"] += 1
        n = STATE["seq"]
    SHOTS.mkdir(parents=True, exist_ok=True)
    return n, SHOTS / f"{n:03d}-{re.sub(r'[^A-Za-z0-9]+', '-', label).strip('-')[:60]}.png"


def log_step(entry):
    with LOCK, open(SHOTS / "steps.jsonl", "a") as f:
        f.write(json.dumps(entry) + "\n")


def is_png(path):
    try:
        return path.is_file() and not path.is_symlink() and path.read_bytes()[:8] == PNG
    except OSError:
        return False


def draw_terminal(target, title, text):
    """The terminal as a picture: the command and what it printed, drawn by Chrome for Testing, headless."""
    chrome = ENV.get("QA_CHROME")
    if not chrome:
        return False
    esc = lambda t: t.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")  # noqa: E731
    page = target.with_suffix(".html")
    page.write_text(
        "<!doctype html><meta charset=utf-8><body style='margin:0;background:#1e1e1e;color:#e6e6e6;font:14px ui-monospace,Menlo,monospace'>"
        f"<div style='background:#333;color:#bbb;padding:6px 12px;font-family:system-ui'>{esc(title)}</div>"
        f"<pre style='white-space:pre-wrap;padding:12px;margin:0'>{esc(text[:12000])}</pre></body>"
    )
    unsandboxed = ["--no-sandbox"] if ENV.get("QA_CHROME_NO_SANDBOX") == "1" else []
    try:
        subprocess.run([chrome, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--no-first-run", "--window-size=1100,800",
                        *unsandboxed, f"--user-data-dir={SHOTS / '.profile'}", f"--screenshot={target}", page.as_uri()],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60, check=False)  # fmt: skip
    except (subprocess.TimeoutExpired, OSError):
        pass
    page.unlink(missing_ok=True)
    return is_png(target)


def terminal(args):
    program, words, stdin = args.get("program"), args.get("args") or [], args.get("stdin")
    why = refused(program, words)
    if not why and stdin is not None and not (program == "unbrowse-node" and words[:1] == ["vault"] and words[1:2] == ["add"]):
        why = "stdin is only for vault add --stored (the password)"
    if why:
        return True, f"refused: {why}"
    cmd, why = command_of(program, words)
    if why:
        return True, why
    started = time.monotonic()
    try:
        done = subprocess.run(cmd, input=(stdin if stdin is None or stdin.endswith("\n") else stdin + "\n"), capture_output=True,
                              text=True, env=child_env(), cwd=str(WORK), timeout=int(args.get("timeout") or 330))  # fmt: skip
        out, err, code = done.stdout, done.stderr, done.returncode
    except subprocess.TimeoutExpired as e:
        out, err, code = (e.stdout or ""), (e.stderr or "") + "\n(no answer in time: stopped)", "timeout"
        out, err = (out.decode() if isinstance(out, bytes) else out), (err.decode() if isinstance(err, bytes) else err)
    ms = int((time.monotonic() - started) * 1000)
    shown = scrub(f"$ {program} {' '.join(words)}" + (" < (typed in)" if stdin is not None else "") + f"\n{out}" + (f"\n{err}" if err else "") + f"\n[exit {code}, {ms} ms]")
    if stdin:
        shown = shown.replace(stdin.strip(), "[typed in]") if len(stdin.strip()) >= 4 else shown
    n, target = step_file(f"{program}-{'-'.join(words[:2])}")
    pictured = draw_terminal(target, f"step {n}: {program} {' '.join(words[:3])}", shown)
    log_step({"n": n, "tool": "terminal", "program": program, "command": scrub(" ".join(words))[:300], "exit": code, "ms": ms, "picture": target.name if pictured else None})
    reply = shown + (f"\npicture: {target}" if pictured else "\npicture: none (no Chrome to draw the terminal)")
    return False, reply


def capture(target):
    """The whole screen, as the owner sees it."""
    system = platform.system()
    if system == "Darwin":
        cmd = [["screencapture", "-x", str(target)]]
    else:
        cmd = [["import", "-window", "root", f"png:{target}"], ["gnome-screenshot", "-f", str(target)]]
    for c in cmd:
        if shutil.which(c[0]):
            try:
                subprocess.run(c, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=30, check=False, env={**child_env(), **({"DISPLAY": ENV["DISPLAY"]} if ENV.get("DISPLAY") else {})})
            except (subprocess.TimeoutExpired, OSError):
                continue
            if is_png(target) and target.stat().st_size > 10000:
                return True
    return False


def window_alive():
    proc = STATE["window"]
    return proc is not None and proc.poll() is None


def press(keys):
    """A shortcut, as the owner presses it: ctrl+2 (cmd on a Mac)."""
    if platform.system() == "Darwin":
        *mods, key = keys.lower().split("+")
        using = ", ".join(f"{'command' if m in ('ctrl', 'cmd') else m} down" for m in mods)
        script = f'tell application "System Events" to keystroke "{key}"' + (f" using {{{using}}}" if using else "")
        done = subprocess.run(["osascript", "-e", script], capture_output=True, text=True, timeout=20, check=False)
    elif shutil.which("xdotool"):
        done = subprocess.run(["xdotool", "key", "--clearmodifiers", keys], capture_output=True, text=True, timeout=20, check=False,
                              env={**child_env(), **({"DISPLAY": ENV["DISPLAY"]} if ENV.get("DISPLAY") else {})})  # fmt: skip
    else:
        return "this runner has no way to press keys (no xdotool)"
    return None if done.returncode == 0 else f"the key press failed: {(done.stderr or done.stdout).strip()[:200]}"


def window(args):
    action = args.get("action")
    label = re.sub(r"[^A-Za-z0-9-]+", "-", str(args.get("name") or action or "window"))[:40]
    if action == "open":
        if window_alive():
            return True, "the window is already open"
        program = ENV.get("QA_WINDOW")
        if not program or not Path(program).is_file():
            return True, f"the window isn't built on this runner ({program})"
        owner = WORK / "owner"
        owner.mkdir(parents=True, exist_ok=True)
        link = owner / ".unbrowse"
        if not link.exists() and ENV.get("UNBROWSE_HOME"):
            link.symlink_to(ENV["UNBROWSE_HOME"])
        env = {**child_env(), "HOME": str(owner), **({"DISPLAY": ENV["DISPLAY"]} if ENV.get("DISPLAY") else {})}
        log = open(SHOTS.parent / "window.log", "ab")
        STATE["window"] = subprocess.Popen([program], env=env, stdout=log, stderr=log, stdin=subprocess.DEVNULL, start_new_session=True)
        time.sleep(float(args.get("wait_s") or 15))
        if not window_alive():
            return True, f"the window exited (code {STATE['window'].returncode}); see window.log"
        return shot(label, "window open")
    if action == "close":
        if not window_alive():
            return False, "no window was open"
        os.killpg(STATE["window"].pid, signal.SIGTERM)
        STATE["window"].wait(timeout=20)
        return False, "the window is closed"
    if action == "key":
        if not window_alive():
            return True, "no window is open: open it first"
        why = press(str(args.get("keys") or ""))
        if why:
            return True, why
        time.sleep(float(args.get("wait_s") or 3))
        return shot(label, f"after {args.get('keys')}")
    if action == "shot":
        after = float(args.get("after_s") or 0)
        if after > 0:
            n, target = step_file(f"window-{label}")
            def later():
                time.sleep(min(after, 120))
                ok = capture(target)
                log_step({"n": n, "tool": "window", "action": "shot", "name": label, "alive": window_alive(), "picture": target.name if ok else None})
            threading.Thread(target=later, daemon=True).start()
            return False, f"the screen will be pictured in {after:g} s, at {target}: carry on, then read that path's name in your note"
        return shot(label, "now")
    return True, "action is open, shot, key or close"


def shot(label, what):
    n, target = step_file(f"window-{label}")
    ok = capture(target)
    log_step({"n": n, "tool": "window", "action": what, "name": label, "alive": window_alive(), "picture": target.name if ok else None})
    if not ok:
        return True, f"the screen couldn't be pictured on this runner ({what}); the window is {'open' if window_alive() else 'not open'}"
    return False, f"the window is {'open' if window_alive() else 'not open'}; picture ({what}): {target}"


TOOLS = [
    {"name": "terminal", "description": "Run one of Unbrowse's own commands in a terminal, as its owner or an agent types it: program unb, unbrowse-node or unbrowse (the npm package), and the words after it. No shell: one command, its words as given. Answers with what it printed, its exit code and a picture of the terminal. stdin only for `unbrowse-node vault add <site> <account> --stored`, the password.",
     "inputSchema": {"type": "object", "properties": {"program": {"type": "string", "enum": ["unb", "unbrowse-node", "unbrowse"]}, "args": {"type": "array", "items": {"type": "string"}}, "stdin": {"type": "string"}, "timeout": {"type": "integer"}}, "required": ["program", "args"]}},
    {"name": "window", "description": "The node's window, as its owner sees it. action open: start it on this node and picture it. shot: picture the screen now, or with after_s a few seconds later while you call another tool (the path comes back at once). key: press a shortcut (keys like ctrl+2) and picture the screen. close: quit it.",
     "inputSchema": {"type": "object", "properties": {"action": {"type": "string", "enum": ["open", "shot", "key", "close"]}, "keys": {"type": "string"}, "after_s": {"type": "number"}, "name": {"type": "string"}, "wait_s": {"type": "number"}}, "required": ["action"]}},
]  # fmt: skip


def handle(msg):
    method, mid = msg.get("method"), msg.get("id")
    if mid is None:
        return None
    if method == "initialize":
        return {"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": (msg.get("params") or {}).get("protocolVersion", "2025-06-18"), "capabilities": {"tools": {}}, "serverInfo": {"name": "qa", "version": "1"}}}
    if method == "tools/list":
        return {"jsonrpc": "2.0", "id": mid, "result": {"tools": TOOLS}}
    if method == "tools/call":
        params = msg.get("params") or {}
        name, arguments = params.get("name"), params.get("arguments") or {}
        try:
            is_error, text = {"terminal": terminal, "window": window}[name](arguments)
        except KeyError:
            return {"jsonrpc": "2.0", "id": mid, "error": {"code": -32602, "message": f"no tool {name}"}}
        except Exception as e:  # noqa: BLE001: the agent reads what broke instead of the server dying
            is_error, text = True, f"the QA tool broke: {type(e).__name__}: {e}"
        return {"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": scrub(text)}], "isError": is_error}}
    if method == "ping":
        return {"jsonrpc": "2.0", "id": mid, "result": {}}
    return {"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": f"no method {method}"}}


def main():
    WORK.mkdir(parents=True, exist_ok=True)
    SHOTS.mkdir(parents=True, exist_ok=True)
    for line in sys.stdin:
        try:
            msg = json.loads(line)
        except ValueError:
            continue
        reply = handle(msg)
        if reply is not None:
            sys.stdout.write(json.dumps(reply) + "\n")
            sys.stdout.flush()
    if window_alive():
        os.killpg(STATE["window"].pid, signal.SIGTERM)


if __name__ == "__main__":
    main()
