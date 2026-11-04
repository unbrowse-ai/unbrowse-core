#!/usr/bin/env python3
"""Checks the agent plugins in integrations/ and the marketplaces at the repository root, without installing anything.

- every JSON file parses: the marketplaces, each plugin's manifest and MCP config, the packages;
- every path a marketplace or manifest names exists, and is the plugin it should be;
- every symbolic link resolves, inside the repository;
- the tools each plugin declares up front are the ones the node serves (unbrowse-node/agent-api.json);
- the skill's copies match skills/unbrowse (integrations/sync-skills.py --check);
- every relative link in the integrations' READMEs points at a file that exists.

    python3 integrations/check.py

CI runs it. Python 3.9+, nothing else.
"""

from __future__ import annotations

import ast
import json
import os
import re
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
SKIP = {"node_modules", "dist", "__pycache__", ".git"}

problems = []


def fail(msg: str) -> None:
    problems.append(msg)


def rel(p: Path) -> str:
    try:
        return str(p.relative_to(REPO))
    except ValueError:
        return str(p)


def walk(root: Path):
    for d, dirs, files in os.walk(root):
        dirs[:] = [x for x in dirs if x not in SKIP]
        for name in files + [x for x in dirs if (Path(d) / x).is_symlink()]:
            yield Path(d) / name


def load_json(p: Path):
    try:
        return json.loads(p.read_text(encoding="utf-8"))
    except FileNotFoundError:
        fail(f"{rel(p)}: missing")
    except ValueError as e:
        fail(f"{rel(p)}: doesn't parse as JSON: {e}")
    return None


def must_exist(p: Path, what: str) -> bool:
    if not p.exists():
        fail(f"{what}: {rel(p)} doesn't exist")
        return False
    return True


def inside_repo(p: Path, what: str) -> Path:
    real = p.resolve()
    if REPO not in real.parents and real != REPO:
        fail(f"{what}: {rel(p)} points outside the repository")
    return real


# ---- every JSON file, every link ----

json_files = [REPO / ".claude-plugin" / "marketplace.json", REPO / ".agents" / "plugins" / "marketplace.json"]
for p in walk(HERE):
    if p.is_symlink():
        target = os.readlink(p)
        if not p.exists():
            fail(f"{rel(p)}: link to {target} doesn't resolve")
        else:
            inside_repo(p, f"link {rel(p)}")
    elif p.suffix == ".json":
        json_files.append(p)
for p in json_files:
    load_json(p)

# ---- the Claude Code marketplace and plugin ----

claude_market = load_json(REPO / ".claude-plugin" / "marketplace.json") or {}
for entry in claude_market.get("plugins", []):
    src = entry.get("source")
    if not isinstance(src, str) or not src.startswith("./"):
        fail(f".claude-plugin/marketplace.json: {entry.get('name')}'s source should be a ./ path, not {src!r}")
        continue
    plugin = REPO / src
    if not must_exist(plugin / ".claude-plugin" / "plugin.json", f"Claude Code plugin {entry.get('name')}"):
        continue
    manifest = load_json(plugin / ".claude-plugin" / "plugin.json") or {}
    if manifest.get("name") != entry.get("name"):
        fail(f"{src}: plugin.json names {manifest.get('name')!r}, the marketplace {entry.get('name')!r}")
    user_config = set((manifest.get("userConfig") or {}).keys())
    mcp_path = plugin / ".mcp.json"
    if must_exist(mcp_path, f"Claude Code plugin {entry.get('name')}'s MCP servers"):
        text = mcp_path.read_text(encoding="utf-8")
        for name in re.findall(r"\$\{user_config\.([A-Za-z0-9_]+)\}", text):
            if name not in user_config:
                fail(f"{rel(mcp_path)}: ${{user_config.{name}}} isn't in plugin.json's userConfig")
        servers = (load_json(mcp_path) or {}).get("mcpServers", {})
        for sname, server in servers.items():
            if not str(server.get("url", "")).endswith("/mcp"):
                fail(f"{rel(mcp_path)}: server {sname} should be the node's /mcp")
    skills = plugin / "skills"
    if skills.is_dir():
        for skill in skills.iterdir():
            must_exist(skill / "SKILL.md", f"Claude Code plugin skill {skill.name}")

# ---- the Codex marketplace and plugin ----

codex_market = load_json(REPO / ".agents" / "plugins" / "marketplace.json") or {}
for entry in codex_market.get("plugins", []):
    src = (entry.get("source") or {}).get("path")
    if not isinstance(src, str) or not src.startswith("./"):
        fail(f".agents/plugins/marketplace.json: {entry.get('name')}'s source.path should be a ./ path, not {src!r}")
        continue
    plugin = REPO / src
    if not must_exist(plugin / ".codex-plugin" / "plugin.json", f"Codex plugin {entry.get('name')}"):
        continue
    manifest = load_json(plugin / ".codex-plugin" / "plugin.json") or {}
    if manifest.get("name") != entry.get("name"):
        fail(f"{src}: plugin.json names {manifest.get('name')!r}, the marketplace {entry.get('name')!r}")
    for key in ("skills", "mcpServers"):
        if key in manifest:
            must_exist(plugin / manifest[key], f"Codex plugin.json's {key}")
    for skill in (plugin / manifest.get("skills", "skills")).iterdir():
        if skill.is_symlink():
            fail(f"{rel(skill)}: Codex skips links when it installs a plugin; carry a copy (integrations/sync-skills.py)")
        must_exist(skill / "SKILL.md", f"Codex plugin skill {skill.name}")
    servers = (load_json(plugin / manifest.get("mcpServers", ".mcp.json")) or {}).get("mcpServers", {})
    for sname, server in servers.items():
        if server.get("bearer_token_env_var") != "UNBROWSE_AGENT_TOKEN":
            fail(f"{src}: server {sname} should send UNBROWSE_AGENT_TOKEN as its bearer token")

# ---- the tools each plugin declares, against what the node serves ----

api = load_json(REPO / "unbrowse-node" / "agent-api.json") or {}
served = [p["tool"] for p in api.get("primitives", [])]
if not served:
    fail("unbrowse-node/agent-api.json lists no primitives")


def same_tools(what: str, names) -> None:
    if list(names) != served:
        fail(f"{what} names {list(names)}; the node serves {served} (unbrowse-node/agent-api.json)")


openclaw = load_json(HERE / "openclaw" / "openclaw.plugin.json") or {}
same_tools("openclaw/openclaw.plugin.json contracts.tools", (openclaw.get("contracts") or {}).get("tools", []))
same_tools("openclaw/openclaw.plugin.json toolMetadata", (openclaw.get("toolMetadata") or {}).keys())
for d in openclaw.get("skills", []):
    must_exist(HERE / "openclaw" / d, "openclaw.plugin.json's skills")
openclaw_pkg = load_json(HERE / "openclaw" / "package.json") or {}
for f in openclaw_pkg.get("files", []):
    if f != "dist":
        must_exist(HERE / "openclaw" / f, "openclaw/package.json's files")

hermes_yaml = (HERE / "hermes" / "plugin.yaml").read_text(encoding="utf-8")
provided = re.search(r"(?m)^provides_tools:\n((?:  - .+\n)+)", hermes_yaml)
same_tools("hermes/plugin.yaml provides_tools", [l[4:].strip() for l in provided.group(1).splitlines()] if provided else [])
tree = ast.parse((HERE / "hermes" / "tools.py").read_text(encoding="utf-8"))
names = next((ast.literal_eval(n.value) for n in tree.body if isinstance(n, ast.Assign) and any(getattr(t, "id", None) == "TOOL_NAMES" for t in n.targets)), ())
same_tools("hermes/tools.py TOOL_NAMES", names)

# ---- the skill and its copies ----

for skill in [REPO / "skills" / "unbrowse" / "SKILL.md", *HERE.glob("*/skills/unbrowse/SKILL.md"), *HERE.glob("*/plugins/*/skills/unbrowse/SKILL.md")]:
    text = skill.read_text(encoding="utf-8") if skill.exists() else ""
    if not re.match(r"---\nname: unbrowse\ndescription: .{80,}\n", text):
        fail(f"{rel(skill)}: front matter should open with name: unbrowse and a description")
r = subprocess.run([sys.executable, "-I", str(HERE / "sync-skills.py"), "--check"], capture_output=True, text=True)
if r.returncode:
    fail(r.stderr.strip() or "sync-skills.py --check failed")

# ---- links in the READMEs, and words that are no longer true ----

STALE = {
    "Wallet, New agent key": "the window's agent keys are under Money (Add agent); `unbrowse agent token` prints the first",
    "pays_usd": "the node pays a route's fee itself; no tool takes pays_usd",
}
for md in [*HERE.glob("**/*.md")]:
    if SKIP & set(md.relative_to(HERE).parts):
        continue
    text = md.read_text(encoding="utf-8")
    for target in re.findall(r"\]\(([^)\s]+)\)", text):
        if re.match(r"[a-z]+:", target) or target.startswith("#"):
            continue
        path = target.split("#", 1)[0]
        if path and not (md.parent / path).exists():
            fail(f"{rel(md)}: link to {target} doesn't resolve")
for p in walk(HERE):
    # The tests name the stale words to check they're gone.
    if p.is_file() and p.suffix in {".md", ".json", ".ts", ".py", ".yaml", ".sh", ".toml"} and p.name != "check.py" and not {"test", "tests"} & set(p.parts):
        text = p.read_text(encoding="utf-8")
        for words, why in STALE.items():
            if words in text:
                fail(f"{rel(p)}: says {words!r}, which is no longer true: {why}")

if problems:
    print(f"integrations/check.py: {len(problems)} problem(s)", file=sys.stderr)
    for p in problems:
        print(f"  {p}", file=sys.stderr)
    sys.exit(1)
print(f"integrations: {len(json_files)} JSON files parse, the marketplaces' plugins and links resolve, and every plugin declares the node's {len(served)} tools")
