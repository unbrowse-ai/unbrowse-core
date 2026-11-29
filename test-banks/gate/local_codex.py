#!/usr/bin/env python3
"""Run a local benchmark agent or judge through the Mac's Codex login."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / ".github" / "scripts"))
from agent_cli import MODEL_KEYS, mcp_servers, parse


MODEL = "gpt-6.2-sol"
TOOLS = ["unbrowse_search", "unbrowse_do", "unbrowse_walk", "unbrowse_browse",
         "unbrowse_observe", "unbrowse_open", "unbrowse_call", "unbrowse_inspect", "unbrowse_judge"]


def emit(kind: str, **fields) -> None:
    print(json.dumps(dict(type=kind, **fields)), flush=True)


def emit_tool(item: dict) -> None:
    emit("assistant", message={"content": [{"type": "tool_use", "id": item["id"],
         "name": f"mcp__{item['server']}__{item['tool']}", "input": item.get("arguments") or {}}]})
    result = item.get("result") or {}
    content = "\n".join(block.get("text", "") for block in result.get("content", [])
                        if block.get("type") == "text")
    emit("user", message={"content": [{"type": "tool_result", "tool_use_id": item["id"],
         "content": content or (item.get("error") or {}).get("message", ""),
         "is_error": item.get("status") != "completed" or bool(result.get("isError"))}]})


def run(args: dict) -> int:
    if not args["stream"] or args["model"] != MODEL or "--strict-mcp-config" not in args["passive"]:
        raise ValueError("local Codex requires stream JSON, GPT-6.2 Sol, and strict MCP configuration")
    env = os.environ.copy()
    for name in (*MODEL_KEYS, "CODEX_API_KEY", "OPENAI_BASE_URL", "CODEX_ACCESS_TOKEN",
                 "UNBROWSE_AGENT_TOKEN", "UNBROWSE_CAPTCHA_SOLVER"):
        env.pop(name, None)

    command = ["codex", "exec", "--json", "--ephemeral", "--ignore-user-config", "--skip-git-repo-check",
               "--sandbox", "read-only", "--disable", "shell_tool", "--disable", "hooks",
               "--disable", "apps", "--disable", "plugins", "--disable", "multi_agent_v2",
               "-m", MODEL, "-c", 'approval_policy="never"',
               "-c", 'model_provider="openai"', "-c", 'forced_login_method="chatgpt"',
               "-c", 'model_reasoning_effort="high"', "-c", 'service_tier="fast"',
               "-c", 'web_search="disabled"', "-c", "project_doc_max_bytes=0"]
    if args["mcp"]:
        servers = mcp_servers(args)
        if args["allowed"] != ["mcp__unbrowse"] or "unbrowse" not in servers:
            raise ValueError("local Codex requires the benchmark's Unbrowse MCP allowlist")
        source = servers["unbrowse"]
        node_env = source["env"]
        env.update({key: node_env[key] for key in ("UNBROWSE_NODE", "UNBROWSE_AGENT_TOKEN")})
        for key, value in {
            "command": source["command"],
            "args": source.get("args", []),
            "env_vars": ["UNBROWSE_NODE", "UNBROWSE_AGENT_TOKEN"],
            "enabled_tools": TOOLS,
            "default_tools_approval_mode": "approve",
            "required": True,
        }.items():
            command.extend(("-c", f"mcp_servers.unbrowse.{key}={json.dumps(value)}"))
    elif args["allowed"]:
        raise ValueError("the local Codex judge requires an empty tool allowlist")

    prompt = "\n\n".join(part for part in (args["system"], args["prompt"]) if part)
    if args["mcp"]:
        prompt = f"Read only public pages. If a site requires a bot check or sign-in, report the gate.\n\n{prompt}"
    final = ""
    failure = ""
    usage = {}
    calls = 0
    with tempfile.TemporaryDirectory(prefix="unbrowse-codex-") as cwd:
        with subprocess.Popen([*command, "-"], cwd=cwd, env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, text=True) as child:
            child.stdin.write(prompt)
            child.stdin.close()
            for line in child.stdout:
                event = json.loads(line)
                kind = event["type"]
                item = event.get("item") or {}
                if kind == "item.completed" and item.get("type") == "mcp_tool_call":
                    calls += 1
                    emit_tool(item)
                    if args["max_turns"] and calls >= args["max_turns"]:
                        failure = f"Codex reached its benchmark tool-call cap ({calls})"
                        child.terminate()
                        break
                elif kind == "item.completed" and item.get("type") == "agent_message":
                    final = item["text"]
                elif kind == "turn.completed":
                    usage = event.get("usage") or {}
                elif kind == "turn.failed":
                    failure = (event.get("error") or {}).get("message", "Codex turn failed")
            if child.wait() and not failure:
                failure = "Codex stopped before completing the task"
    emit("result", result=failure or final, is_error=bool(failure), num_turns=calls,
         usage=usage, agent_cli={"cli": "codex", "model": MODEL, "used_fallback": False})
    return int(bool(failure))


if __name__ == "__main__":
    try:
        sys.exit(run(parse(sys.argv[1:])))
    except (OSError, ValueError, KeyError) as error:
        print(f"local Codex: {error}", file=sys.stderr)
        sys.exit(2)
