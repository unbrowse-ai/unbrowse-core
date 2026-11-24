#!/usr/bin/env python3
"""The one place CI asks a model, and one switch between the CLIs that do it.

CI calls this exactly as it used to call Claude Code — `-p "<prompt>" --output-format stream-json …` — and this
answers in the same shape either way (a `result` object with `result`, `total_cost_usd`, `num_turns`, `usage`, or the
same lines streaming), so every reader of it (`qa/costs.py`, the workflows' `jq`, the dashboards) is unchanged.

    AGENT_CLI=claude    (default) exec the pinned Claude CLI with the argv untouched: nothing changes.
    AGENT_CLI=opencode  run the same job through `opencode run`, with the things the Claude CLI takes as flags but
                        opencode has none for enforced here instead, because dropping them would loosen a check:

                        --max-turns N        stop after N steps
                        --max-budget-usd X   no dollars on a subscription: this caps BILLED TOKENS at AGENT_MAX_TOKENS
                                             (input + cache-write + output, which is what a run costs), default
                                             AGENT_MAX_TOKENS=2000000. The first cap was 224,782 — double the
                                             heaviest Claude session CI had measured (112,391) — until a one-word
                                             answer on opencode measured 89,050 input tokens: it loads the repo's
                                             agent guide and the tool schemas on every run, so a session of twenty
                                             turns is past that. Lewis raised it to 2M on 24 Nov 2026.
                        --tools/--allowedTools/--disallowedTools   written into `opencode.json`'s `permission`, so the
                                             autofix keeps its "no shell, no web"
                        --strict-mcp-config/--mcp-config           written into `opencode.json`'s `mcp`
                        --no-session-persistence                   `--archived`, so a CI run stays out of the list
                        --setting-sources project                   the project config is read anyway

A flag that cannot be honoured exactly is refused by name, never quietly dropped.
"""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import time

BILLED_TOKENS_DEFAULT = 2_000_000

# What each CLI's tool name is in the other's vocabulary, for the permission it becomes.
TOOL = {
    "read": "read", "grep": "grep", "glob": "glob", "edit": "edit", "write": "write", "bash": "bash",
    "webfetch": "webfetch", "websearch": "websearch", "notebookedit": "notebook", "task": "task",
}

# Flags this script understands; anything else Claude-specific and unhonourable is refused.
FLAGS_WITH_VALUE = {
    "-p", "--print", "--output-format", "--mcp-config", "--tools", "--allowedTools", "--disallowedTools",
    "--max-turns", "--max-budget-usd", "--append-system-prompt", "--model", "--setting-sources", "--agents",
}
FLAGS_BARE = {"--verbose", "--strict-mcp-config", "--no-session-persistence"}


def claude_bin() -> str:
    named = os.environ.get("CLAUDE_BIN")
    if named:
        return named
    here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    return os.path.join(here, "tools", "claude-cli", "node_modules", ".bin", "claude")


def parse(argv: list[str]) -> dict:
    """The argv as the few things this script needs, and the refusal for anything it cannot honour."""
    out = {"prompt": "", "stream": False, "mcp": None, "tools": None, "allowed": None, "disallowed": None,
           "max_turns": None, "tokens": None, "system": None, "model": None, "passive": []}
    i = 0
    while i < len(argv):
        a = argv[i]
        key = a.split("=", 1)[0]
        value = a.split("=", 1)[1] if "=" in a else None
        if key in FLAGS_WITH_VALUE:
            if value is None:
                i += 1
                value = argv[i] if i < len(argv) else ""
            if key in ("-p", "--print"):
                out["prompt"] = value
            elif key == "--output-format":
                out["stream"] = value == "stream-json"
            elif key == "--mcp-config":
                out["mcp"] = value
            elif key == "--tools":
                out["tools"] = [t.strip() for t in value.split(",") if t.strip()]
            elif key == "--allowedTools":
                out["allowed"] = [t.strip() for t in value.split(",") if t.strip()]
            elif key == "--disallowedTools":
                out["disallowed"] = [t.strip() for t in value.split(",") if t.strip()]
            elif key == "--max-turns":
                out["max_turns"] = int(value)
            elif key == "--max-budget-usd":
                out["tokens"] = int(os.environ.get("AGENT_MAX_TOKENS") or BILLED_TOKENS_DEFAULT)
            elif key == "--append-system-prompt":
                out["system"] = value
            elif key == "--model":
                out["model"] = value
            elif key == "--setting-sources":
                if value.strip() != "project":
                    raise SystemExit(f"agent_cli: --setting-sources {value!r} is not carried over; only 'project' is")
            elif key == "--agents":
                raise SystemExit("agent_cli: --agents has no equivalent in opencode; say which agent with --agent")
        elif a in FLAGS_BARE:
            out["passive"].append(a)
        elif a.startswith("-"):
            raise SystemExit(f"agent_cli: {a} is not carried over to opencode; add the mapping or run this job on claude")
        else:
            out["prompt"] = (out["prompt"] + " " + a).strip()
        i += 1
    if not out["prompt"]:
        raise SystemExit("agent_cli: no prompt (-p)")
    return out


def opened(args: dict, workspace: str) -> list[str]:
    """The permission map opencode reads, from the tool lists Claude's CLI takes."""
    deny = {TOOL.get(t.lower(), t.lower()): "deny" for t in (args["disallowed"] or [])}
    if args["allowed"] is not None:
        allow = {TOOL.get(t.lower(), t.lower()) for t in args["allowed"]}
        # An allow list is a closed set: everything it does not name is denied.
        for name in set(TOOL.values()) | {"bash", "webfetch", "websearch"}:
            if name not in allow:
                deny.setdefault(name, "deny")
    return deny


def opencode_config(args: dict, workspace: str) -> str | None:
    """The `opencode.json` this run needs, written outside the checkout unless the checkout already has one."""
    cfg: dict = {}
    if args["mcp"]:
        try:
            servers = json.load(open(args["mcp"]))["mcpServers"]
        except (OSError, ValueError, KeyError) as e:
            raise SystemExit(f"agent_cli: --mcp-config {args['mcp']} is not an MCP config ({e})")
        cfg["mcp"] = {
            name: {"type": "local", "command": [d["command"], *d.get("args", [])], "environment": d.get("env", {}), "enabled": True}
            for name, d in servers.items()
        }
    permission = opened(args, workspace)
    if permission:
        cfg["permission"] = permission
    if not cfg:
        return None
    path = os.path.join(workspace, "opencode.json")
    if os.path.exists(path):
        return None  # the repository's own config is the repository's business
    with open(path, "w", encoding="utf-8") as f:
        json.dump(cfg, f, indent=1)
        f.write("\n")
    return path


def run_opencode(args: dict, workspace: str) -> int:
    model = args["model"] or os.environ.get("AGENT_MODEL") or "opencode-go/deepseek-v4.1-flash"
    prompt = args["prompt"] if not args["system"] else f"{args['system']}\n\n{args['prompt']}"
    written = opencode_config(args, workspace)
    argv = ["opencode", "run", "--format", "json", "-m", model, "--archived", prompt]
    if not opened(args, workspace):
        argv.insert(-1, "--auto")
    tokens_cap = args["tokens"]
    turns_cap = args["max_turns"]
    started = time.time()
    texts: list[str] = []
    usage = {"input_tokens": 0, "output_tokens": 0, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0}
    turns = 0
    stopped = None
    try:
        # The child's own words are kept: a run that dies before it says anything in JSON — a missing provider, a
        # flag this version doesn't know, a config it rejects — is exactly the run someone has to diagnose, and
        # throwing its stderr away is how a switch like this fails silently. Anything that isn't one of its events
        # goes to our stderr, which the workflow's log keeps.
        child = subprocess.Popen(argv, cwd=workspace, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        said = []
        for line in child.stdout:
            try:
                event = json.loads(line)
            except ValueError:
                if line.strip():
                    said.append(line.rstrip())
                    print(line.rstrip(), file=sys.stderr, flush=True)
                continue
            if event.get("type") == "text":
                texts.append(event.get("part", {}).get("text", ""))
            elif event.get("type") == "step_start":
                turns += 1
                if turns_cap is not None and turns > turns_cap:
                    stopped = f"the turn cap ({turns_cap})"
                    break
            elif event.get("type") == "step_finish":
                part = event.get("part", {})
                t = part.get("tokens") or {}
                cache = t.get("cache") or {}
                usage["input_tokens"] += int(t.get("input") or 0)
                usage["output_tokens"] += int(t.get("output") or 0)
                usage["cache_creation_input_tokens"] += int(cache.get("write") or 0)
                usage["cache_read_input_tokens"] += int(cache.get("read") or 0)
                billed = usage["input_tokens"] + usage["cache_creation_input_tokens"] + usage["output_tokens"]
                if tokens_cap is not None and billed > tokens_cap:
                    stopped = f"the token cap ({tokens_cap} billed tokens)"
                    break
        if stopped:
            child.kill()
        code = child.wait(timeout=60)
        # A child that died without saying anything is not a run that succeeded: whatever it said goes with the answer.
        if stopped is None and code != 0:
            stopped = f"the model CLI exited {code}" + (f": {said[-1]}" if said else "")
    finally:
        if written:
            try:
                os.remove(written)
            except OSError:
                pass
    text = "".join(texts)
    result = {
        "type": "result",
        "subtype": "success" if stopped is None else "error_max_turns",
        "is_error": stopped is not None,
        "result": text if stopped is None else f"{text}\n\nagent_cli: stopped at {stopped}",
        "total_cost_usd": 0.0,
        "num_turns": turns,
        "duration_ms": int((time.time() - started) * 1000),
        "usage": usage,
        "agent_cli": {"cli": "opencode", "model": model, "said": said[-6:]},
    }
    if args["stream"]:
        for t in texts:
            print(json.dumps({"type": "assistant", "message": {"content": [{"type": "text", "text": t}]}}), flush=True)
    print(json.dumps(result), flush=True)
    return 0 if stopped is None else 1


def main(argv: list[str]) -> int:
    if os.environ.get("AGENT_CLI", "claude") == "claude":
        real = claude_bin()
        if not os.access(real, os.X_OK):
            print(f"agent_cli: {real} is not there (set CLAUDE_BIN, or AGENT_CLI=opencode)", file=sys.stderr)
            return 127
        os.execv(real, [real, *argv])
    args = parse(argv)
    workspace = os.environ.get("GITHUB_WORKSPACE") or os.getcwd()
    if not shutil.which("opencode"):
        print("agent_cli: AGENT_CLI=opencode but no `opencode` on PATH", file=sys.stderr)
        return 127
    return run_opencode(args, workspace)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
