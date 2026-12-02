#!/usr/bin/env python3
"""Standing regression contract: every Unbrowse CI model workflow uses the
pinned Claude Code CLI with Claude subscription OAuth (CLAUDE_CODE_OAUTH_TOKEN)
through agent_cli.py — never ChatGPT OAuth and never paid API keys."""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / ".github/workflows"

MODEL_WORKFLOWS = (
    "bank.yml",
    "gate-bank.yml",
    "opencode-review.yml",
    "opencode-steward.yml",
    "pr-agent-checks.yml",
    "qa.yml",
    "sdk-polish.yml",
    "staging-autofix.yml",
)

FORBIDDEN_SECRETS = re.compile(
    r"secrets\.(OPENCODE_API_KEY|OPENAI_API_KEY|ORCAROUTER_API_KEY|ANTHROPIC_API_KEY|"
    r"OPENCODE_CHATGPT_ACCESS_TOKEN|OPENCODE_CHATGPT_CREDENTIAL_KEY)\b"
)

failures = []


def check(cond: bool, msg: str) -> None:
    if not cond:
        failures.append(msg)


def top_level_env(text: str) -> dict:
    """Parse top-level `env:` key/value lines without external PyYAML."""
    env = {}
    in_env = False
    for line in text.splitlines():
        if re.match(r"^env:\s*$", line):
            in_env = True
            continue
        if in_env:
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            if not line.startswith(" "):
                break
            m = re.match(r"^\s+([A-Z0-9_]+):\s*(.+?)\s*$", line)
            if m:
                env[m.group(1)] = m.group(2).strip("'\"")
    return env


for path in sorted(WORKFLOWS.glob("*.yml")):
    text = path.read_text(encoding="utf-8")
    check(
        not FORBIDDEN_SECRETS.search(text),
        f"{path.name}: references forbidden API-key or ChatGPT OAuth secret",
    )
    check(
        not re.search(r"vars\.AGENT_(AUTH|CLI|MODEL)\b", text),
        f"{path.name}: reads vars.AGENT_* instead of pinning Claude",
    )

for name in MODEL_WORKFLOWS:
    path = WORKFLOWS / name
    text = path.read_text(encoding="utf-8")
    env = top_level_env(text)
    check(env.get("AGENT_CLI") == "claude", f"{name}: workflow env AGENT_CLI must be 'claude' (got {env.get('AGENT_CLI')!r})")
    check(env.get("AGENT_AUTH") == "claude", f"{name}: workflow env AGENT_AUTH must be 'claude' (got {env.get('AGENT_AUTH')!r})")
    check(".github/tools/claude-cli" in text, f"{name}: must install pinned .github/tools/claude-cli")
    check("CLAUDE_CODE_OAUTH_TOKEN" in text, f"{name}: must pass CLAUDE_CODE_OAUTH_TOKEN")
    check("@opencode/cli" not in text, f"{name}: must not install @opencode/cli")
    check("--check-subscription" not in text, f"{name}: must not run ChatGPT --check-subscription")

# gate-1k.yml forwards Claude OAuth secrets to gate-bank.yml
gate_1k = (WORKFLOWS / "gate-1k.yml").read_text(encoding="utf-8")
check(
    "CLAUDE_CODE_OAUTH_TOKEN" in gate_1k and "CLAUDE_CODE_OAUTH_TOKEN_2" in gate_1k,
    "gate-1k.yml: must forward CLAUDE_CODE_OAUTH_TOKEN and CLAUDE_CODE_OAUTH_TOKEN_2",
)

if failures:
    print("CI_CLAUDE_OAUTH_FAIL")
    for f in failures:
        print(f"  - {f}")
    sys.exit(1)

print("CI_CLAUDE_OAUTH_OK")
