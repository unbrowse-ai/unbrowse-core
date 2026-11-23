"""The one place CI asks a model: the switch, and the caps opencode has no flag for.

Every test stands a fake CLI in for the real one, so nothing here calls a model:
`AGENT_CLI=claude` must hand the argv through untouched, `AGENT_CLI=opencode` must build the same job
(`--format json`, the model, the prompt, the MCP servers, the permissions) and must enforce the turn and token
caps itself, because dropping them would loosen a check rather than swap a product.
"""
import json
import os
import pathlib
import stat
import subprocess
import sys
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
SCRIPT = HERE.parent / "agent_cli.py"


def fake(directory: pathlib.Path, name: str, body: str) -> pathlib.Path:
    path = directory / name
    path.write_text("#!/bin/sh\n" + body)
    path.chmod(path.stat().st_mode | stat.S_IEXEC)
    return path


def run(env: dict, argv: list) -> subprocess.CompletedProcess:
    full = dict(os.environ, **env)
    full.pop("CLAUDE_BIN", None) if "CLAUDE_BIN" not in env else None
    return subprocess.run([sys.executable, str(SCRIPT), *argv], env=full, capture_output=True, text=True)


class ClaudeIsTheDefault(unittest.TestCase):
    def test_the_argv_is_handed_to_claude_untouched(self):
        """No AGENT_CLI: the pinned CLI is run with exactly what CI passed, so nothing changes until it is flipped."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            seen = d / "argv.txt"
            claude = fake(d, "claude", f'printf "%s\\n" "$@" > "{seen}"\nprintf \'{{"type":"result","result":"ok"}}\\n\'\n')
            got = run({"CLAUDE_BIN": str(claude)}, ["-p", "hello", "--output-format", "json", "--max-turns", "7"])
            self.assertEqual(got.returncode, 0, got.stderr)
            self.assertEqual(seen.read_text().strip().split("\n"), ["-p", "hello", "--output-format", "json", "--max-turns", "7"])
            self.assertIn('"result":"ok"', got.stdout)

    def test_no_cli_at_all_says_so_and_does_not_pretend(self):
        got = run({"CLAUDE_BIN": "/nonexistent/claude"}, ["-p", "x"])
        self.assertEqual(got.returncode, 127)
        self.assertIn("is not there", got.stderr)


class OpencodeCarriesTheSameJob(unittest.TestCase):
    def fake_opencode(self, d: pathlib.Path, events: list) -> pathlib.Path:
        """A stand-in that records its argv and answers with these NDJSON events."""
        argv = d / "argv.txt"
        lines = "\\n".join(json.dumps(e).replace('"', '\\"') for e in events)
        body = f'printf "%s\\n" "$@" > "{argv}"\nprintf "{lines}\\n"\n'
        return fake(d, "opencode", body)

    def test_the_job_is_rebuilt_with_the_mcp_servers_and_the_permissions(self):
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [
                {"type": "text", "part": {"text": "no bugs found"}},
                {"type": "step_start"},
                {"type": "step_finish", "part": {"tokens": {"input": 100, "output": 20, "cache": {"read": 5, "write": 7}}}},
            ])
            mcp = d / "mcp.json"
            mcp.write_text(json.dumps({"mcpServers": {"unbrowse": {"command": "/x/unb", "args": ["mcp"], "env": {"K": "V"}}}}))
            got = run(
                {"AGENT_CLI": "opencode", "PATH": f"{d}:{os.environ['PATH']}", "GITHUB_WORKSPACE": str(d), "AGENT_MODEL": "opencode-go/deepseek-v4.1-flash"},
                ["-p", "review it", "--output-format", "json", "--strict-mcp-config", "--mcp-config", str(mcp),
                 "--tools", "Read,Grep", "--allowedTools", "Read,Grep", "--disallowedTools", "Bash,WebFetch",
                 "--max-turns", "40", "--max-budget-usd", "3", "--no-session-persistence", "--setting-sources", "project"],
            )
            self.assertEqual(got.returncode, 0, got.stderr)
            argv = (d / "argv.txt").read_text().split("\n")
            self.assertEqual(argv[:4], ["run", "--format", "json", "-m"])
            self.assertEqual(argv[4], "opencode-go/deepseek-v4.1-flash")
            self.assertIn("--archived", argv)
            self.assertIn("review it", argv)
            self.assertNotIn("--auto", argv, "a permission map is given, so nothing is auto-approved")
            result = json.loads(got.stdout.strip().splitlines()[-1])
            self.assertEqual((result["is_error"], result["result"]), (False, "no bugs found"))
            self.assertEqual(result["usage"]["input_tokens"], 100)
            self.assertEqual(result["usage"]["cache_creation_input_tokens"], 7)
            self.assertFalse((d / "opencode.json").exists(), "the config this run wrote is taken away again")

    def test_the_caps_are_enforced_here_because_opencode_has_no_flag_for_them(self):
        """`--max-budget-usd` becomes a cap on billed tokens: past it the child is stopped, and the answer says so."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            big = {"type": "step_finish", "part": {"tokens": {"input": 400_000, "output": 1_000, "cache": {"read": 0, "write": 0}}}}
            self.fake_opencode(d, [{"type": "text", "part": {"text": "working"}}, big])
            got = run({"AGENT_CLI": "opencode", "PATH": f"{d}:{os.environ['PATH']}", "GITHUB_WORKSPACE": str(d), "AGENT_MAX_TOKENS": "1000"},
                      ["-p", "x", "--output-format", "json", "--max-budget-usd", "3"])
            result = json.loads(got.stdout.strip().splitlines()[-1])
            self.assertTrue(result["is_error"])
            self.assertIn("token cap (1000 billed tokens)", result["result"])
            self.assertEqual(got.returncode, 1, "a capped run is not a success")

    def test_what_the_child_says_when_it_dies_is_kept(self):
        """A run that dies before it says anything in JSON — a missing provider, a flag it doesn't know — is exactly the
        run someone has to diagnose, so its own words go to the log and into the answer, never to /dev/null."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            path = d / "opencode"
            path.write_text("#!/bin/sh\necho 'provider opencode-go is not configured' >&2\nexit 3\n")
            path.chmod(path.stat().st_mode | stat.S_IEXEC)
            got = run({"AGENT_CLI": "opencode", "PATH": f"{d}:{os.environ['PATH']}", "GITHUB_WORKSPACE": str(d)},
                      ["-p", "x", "--output-format", "json"])
            self.assertIn("provider opencode-go is not configured", got.stderr, "the child's stderr reaches the log")
            result = json.loads(got.stdout.strip().splitlines()[-1])
            self.assertTrue(result["is_error"])
            self.assertIn("provider opencode-go is not configured", " ".join(result["agent_cli"]["said"]))

    def test_a_flag_it_cannot_honour_is_refused_by_name(self):
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "text", "part": {"text": "unused"}}])
            got = run({"AGENT_CLI": "opencode", "PATH": f"{d}:{os.environ['PATH']}"}, ["-p", "x", "--agents", "a.json"])
            self.assertNotEqual(got.returncode, 0)
            self.assertIn("--agents has no equivalent", got.stderr)


if __name__ == "__main__":
    unittest.main()
