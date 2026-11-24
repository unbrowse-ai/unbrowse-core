"""The one place CI asks a model: the switch, and the caps opencode has no flag for.

Every test stands a fake CLI in for the real one, so nothing here calls a model:
`AGENT_CLI=claude` must hand the argv through untouched, `AGENT_CLI=opencode` must build the same job
(`--format json`, the model, the prompt, the MCP servers, the permissions) and must enforce the turn and token
caps itself, because dropping them would loosen a check rather than swap a product.
"""
from __future__ import annotations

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


def run(env: dict, argv: list, cwd: pathlib.Path | None = None) -> subprocess.CompletedProcess:
    full = dict(os.environ, **env)
    full.pop("CLAUDE_BIN", None) if "CLAUDE_BIN" not in env else None
    return subprocess.run([sys.executable, str(SCRIPT), *argv], env=full, capture_output=True, text=True,
                          cwd=str(cwd) if cwd else None)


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
                cwd=d,
            )
            self.assertEqual(got.returncode, 0, got.stderr)
            argv = (d / "argv.txt").read_text().split("\n")
            self.assertEqual(argv[:5], ["--standalone", "run", "--format", "json", "-m"])
            self.assertEqual(argv[5], "opencode-go/deepseek-v4.1-flash")
            self.assertIn("--archived", argv)
            self.assertIn("review it", argv)
            self.assertNotIn("--auto", argv, "a permission map is given, so nothing is auto-approved")
            result = json.loads(got.stdout.strip().splitlines()[-1])
            self.assertEqual((result["is_error"], result["result"]), (False, "no bugs found"))
            self.assertEqual(result["usage"]["input_tokens"], 100)
            self.assertEqual(result["usage"]["cache_creation_input_tokens"], 7)
            self.assertFalse((d / "opencode.json").exists(), "nothing of the run is written into the folder it runs in")

    def test_the_caps_are_enforced_here_because_opencode_has_no_flag_for_them(self):
        """`--max-budget-usd` becomes a cap on billed tokens: past it the child is stopped, and the answer says so."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            big = {"type": "step_finish", "part": {"tokens": {"input": 400_000, "output": 1_000, "cache": {"read": 0, "write": 0}}}}
            self.fake_opencode(d, [{"type": "text", "part": {"text": "working"}}, big])
            got = run({"AGENT_CLI": "opencode", "PATH": f"{d}:{os.environ['PATH']}", "GITHUB_WORKSPACE": str(d), "AGENT_MAX_TOKENS": "1000"},
                      ["-p", "x", "--output-format", "json", "--max-budget-usd", "3"], cwd=d)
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
                      ["-p", "x", "--output-format", "json"], cwd=d)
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


class OpencodeTwoIsTheCliCIInstalls(unittest.TestCase):
    """The switch targets opencode 2.x: its permission rule list, its tool names, its events. A fake CLI stands in,
    and the config it would read is kept before the wrapper takes it away, so the checks are read, not assumed."""

    def fake_opencode(self, d: pathlib.Path, events: list, exit_code: int = 0) -> pathlib.Path:
        argv, cwd, home, config = d / "argv.json", d / "cwd.txt", d / "home.txt", d / "config.json"
        lines = "\\n".join(json.dumps(e).replace('"', '\\"') for e in events)
        body = (f'python3 -c \'import json, sys; json.dump(sys.argv[1:], open("{argv}", "w"))\' "$@"\n'
                f'pwd > "{cwd}"\nprintf "%s" "$HOME" > "{home}"\n'
                f'cfg="${{OPENCODE_CONFIG:-opencode.json}}"; [ -f "$cfg" ] && cp "$cfg" "{config}"\n'
                f'printf "{lines}\\n"\nexit {exit_code}\n')
        return fake(d, "opencode", body)

    def argv(self, d: pathlib.Path) -> list:
        return json.loads((d / "argv.json").read_text())

    def env(self, d: pathlib.Path, **extra) -> dict:
        return {"AGENT_CLI": "opencode", "PATH": f"{d}:{os.environ['PATH']}", "GITHUB_WORKSPACE": str(d), **extra}

    def test_a_closed_allow_list_is_a_deny_all_with_the_named_tools_allowed(self):
        """Claude's --allowedTools is a closed set. opencode 2.x reads ordered rules, last match wins, and its base
        policy allows everything — so the closed set is a deny-all first, then the allows, or the check is loosened."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "text", "part": {"text": "ok"}}])
            got = run(self.env(d), ["-p", "x", "--output-format", "json",
                                    "--allowedTools", "Read,Write,mcp__unbrowse__unbrowse_do,mcp__qa",
                                    "--disallowedTools", "Bash,WebFetch,Read(/tmp/**)"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            cfg = json.loads((d / "config.json").read_text())
            rules = cfg["permissions"]
            self.assertEqual(rules[0], {"action": "*", "resource": "*", "effect": "deny"})
            self.assertIn({"action": "read", "resource": "*", "effect": "allow"}, rules)
            self.assertIn({"action": "edit", "resource": "*", "effect": "allow"}, rules, "write is the edit action in 2.x")
            self.assertIn({"action": "unbrowse_unbrowse_do", "resource": "*", "effect": "allow"}, rules)
            self.assertIn({"action": "qa_*", "resource": "*", "effect": "allow"}, rules, "a server prefix allows its tools")
            self.assertIn({"action": "shell", "resource": "*", "effect": "deny"}, rules, "bash is shell in 2.x")
            self.assertIn({"action": "read", "resource": "/tmp/*", "effect": "deny"}, rules)
            self.assertLess(rules.index({"action": "shell", "resource": "*", "effect": "deny"}), len(rules))
            self.assertNotIn("--auto", self.argv(d), "a restricted run is not auto-approved")

    def test_the_skill_tool_speaks_the_readers_vocabulary(self):
        """skill_trigger.py reads the skill a session opened from Claude's Skill input (`skill`, `command` or
        `name`); opencode's tool is handed `{id: …}`. The stream is the readers' shape either way."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [
                {"type": "tool_use", "part": {"id": "c1", "tool": "skill", "state": {"status": "completed", "input": {"id": "test-skill"}, "output": "ok"}}},
                {"type": "text", "part": {"text": "done"}},
            ])
            got = run(self.env(d), ["-p", "x", "--output-format", "stream-json", "--allowedTools", "Skill"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            events = [json.loads(line) for line in got.stdout.splitlines()]
            use = next(b for e in events if e.get("type") == "assistant"
                       for b in e["message"]["content"] if b.get("type") == "tool_use")
            self.assertEqual(use["name"], "Skill")
            self.assertEqual(use["input"].get("skill"), "test-skill")

    def test_a_tool_that_shares_an_action_does_not_take_the_allowed_sibling_with_it(self):
        """2.x folds write/edit/patch into one `edit` action, and QA and the autofix allow Write while denying Edit
        (in Claude they are two tools). Denying the shared action wholesale would make the allow meaningless, so a
        sibling's allow governs it; a deny of a path still applies to that path."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "text", "part": {"text": "ok"}}])
            got = run(self.env(d), ["-p", "x", "--output-format", "json", "--allowedTools", "Read,Write",
                                    "--disallowedTools", "Edit,NotebookEdit,Write(/tmp/**)"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            rules = json.loads((d / "config.json").read_text())["permissions"]
            self.assertIn({"action": "edit", "resource": "*", "effect": "allow"}, rules)
            self.assertNotIn({"action": "edit", "resource": "*", "effect": "deny"}, rules,
                             "a sibling tool's allow governs the shared action")
            self.assertTrue(any(r == {"action": "edit", "resource": "/tmp/*", "effect": "deny"} for r in rules),
                            "a deny with a path still applies")

    def test_a_disallow_list_alone_denies_by_name_and_leaves_the_rest(self):
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "text", "part": {"text": "ok"}}])
            got = run(self.env(d), ["-p", "x", "--output-format", "json", "--disallowedTools", "Bash,Task,Skill"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            rules = json.loads((d / "config.json").read_text())["permissions"]
            self.assertEqual(rules, [{"action": "shell", "resource": "*", "effect": "deny"},
                                     {"action": "subagent", "resource": "*", "effect": "deny"},
                                     {"action": "skill", "resource": "*", "effect": "deny"}])

    def test_the_mcp_servers_are_the_shape_opencode_2_reads(self):
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "text", "part": {"text": "ok"}}])
            mcp = d / "mcp.json"
            mcp.write_text(json.dumps({"mcpServers": {"unbrowse": {"command": "/x/unb", "args": ["mcp"], "env": {"K": "V"}}}}))
            got = run(self.env(d), ["-p", "x", "--output-format", "json", "--mcp-config", str(mcp)], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            cfg = json.loads((d / "config.json").read_text())
            self.assertEqual(cfg["mcp"], {"servers": {"unbrowse": {"type": "local", "command": ["/x/unb", "mcp"],
                                                                   "environment": {"K": "V"}, "enabled": True}}})

    def test_the_stream_carries_the_tool_events_and_the_init_the_readers_need(self):
        """run_gate.py, tool_choice.py and skill_trigger.py read Claude-shaped events: assistant tool_use, user
        tool_result, and a system/init naming the tools in hand. The wrapper answers in that shape either way."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            server = d / "mini_mcp.py"
            server.write_text(
                "import json, sys\n"
                "for line in sys.stdin:\n"
                "    m = json.loads(line)\n"
                "    if m.get('id') == 1:\n"
                "        print(json.dumps({'jsonrpc': '2.0', 'id': 1, 'result': {'protocolVersion': '2024-11-05', 'capabilities': {'tools': {}}, 'serverInfo': {'name': 'mini', 'version': '0'}}}), flush=True)\n"
                "    elif m.get('id') == 2:\n"
                "        print(json.dumps({'jsonrpc': '2.0', 'id': 2, 'result': {'tools': [{'name': 'echo_answer', 'inputSchema': {'type': 'object'}}]}}), flush=True)\n")
            mcp = d / "mcp.json"
            mcp.write_text(json.dumps({"mcpServers": {"mini": {"command": sys.executable, "args": [str(server)]}}}))
            self.fake_opencode(d, [
                {"type": "step_start"},
                {"type": "tool_use", "part": {"id": "call_1", "tool": "mini_echo_answer",
                                              "state": {"status": "completed", "input": {"word": "banana"}, "output": "the answer is banana"}}},
                {"type": "text", "part": {"text": "the answer is banana"}},
                {"type": "step_finish", "part": {"tokens": {"input": 10, "output": 5}}},
            ])
            got = run(self.env(d), ["-p", "x", "--output-format", "stream-json", "--mcp-config", str(mcp),
                                    "--allowedTools", "mcp__mini"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            events = [json.loads(line) for line in got.stdout.splitlines()]
            init = next(e for e in events if e.get("type") == "system" and e.get("subtype") == "init")
            self.assertIn("mcp__mini__echo_answer", init["tools"], "the init names the server's real tools, queried from it")
            use = next(b for e in events if e.get("type") == "assistant"
                       for b in e["message"]["content"] if b.get("type") == "tool_use")
            self.assertEqual((use["id"], use["name"], use["input"]), ("call_1", "mcp__mini__echo_answer", {"word": "banana"}))
            res = next(b for e in events if e.get("type") == "user"
                       for b in e["message"]["content"] if b.get("type") == "tool_result")
            self.assertEqual((res["tool_use_id"], res["content"], res["is_error"]), ("call_1", "the answer is banana", False))
            self.assertEqual(events[-1]["type"], "result")

    def test_a_bare_model_alias_is_claude_vocabulary_and_becomes_the_switchs_model(self):
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "text", "part": {"text": "ok"}}])
            got = run(self.env(d, AGENT_MODEL="opencode-go/deepseek-v4.1-flash"),
                      ["-p", "x", "--output-format", "json", "--model", "sonnet"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            argv = self.argv(d)
            self.assertEqual(argv[argv.index("-m") + 1], "opencode-go/deepseek-v4.1-flash")

    def test_a_model_with_a_provider_is_carried_untouched(self):
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "text", "part": {"text": "ok"}}])
            got = run(self.env(d), ["-p", "x", "--output-format", "json", "--model", "anthropic/claude-x"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            argv = self.argv(d)
            self.assertEqual(argv[argv.index("-m") + 1], "anthropic/claude-x")

    def test_the_system_prompt_reaches_the_model(self):
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "text", "part": {"text": "ok"}}])
            got = run(self.env(d), ["-p", "the task", "--output-format", "json", "--system-prompt", "the harness rules"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            self.assertIn("the harness rules\n\nthe task", self.argv(d))

    def test_an_error_event_the_child_answers_with_is_not_dropped(self):
        """opencode answers a refusal (a provider with no route, a bad credential) as a JSON error event. Dropping it
        is how a switch fails silently: the words reach the log and the answer."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "error", "error": {"type": "provider.auth", "message": "Invalid credential"}}], exit_code=1)
            got = run(self.env(d), ["-p", "x", "--output-format", "json"], cwd=d)
            self.assertEqual(got.returncode, 1)
            self.assertIn("Invalid credential", got.stderr)
            result = json.loads(got.stdout.strip().splitlines()[-1])
            self.assertTrue(result["is_error"])
            self.assertIn("Invalid credential", " ".join(result["agent_cli"]["said"]))

    def test_the_stop_reason_reaches_the_log_even_when_stdout_is_a_file(self):
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            big = {"type": "step_finish", "part": {"tokens": {"input": 400_000, "output": 1_000}}}
            self.fake_opencode(d, [{"type": "text", "part": {"text": "working"}}, big])
            got = run(self.env(d, AGENT_MAX_TOKENS="1000"), ["-p", "x", "--output-format", "json", "--max-budget-usd", "3"], cwd=d)
            self.assertEqual(got.returncode, 1)
            self.assertIn("stopped at the token cap", got.stderr)

    def test_the_workspace_is_the_callers_directory(self):
        """The skill sessions cd into a project of their own before asking; the config and the child's cwd belong
        there, not in GITHUB_WORKSPACE, or the skills are not the ones the session reads."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "text", "part": {"text": "ok"}}])
            got = run(self.env(d), ["-p", "x", "--output-format", "json", "--allowedTools", "Skill"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            self.assertEqual(os.path.realpath((d / "cwd.txt").read_text().strip()), os.path.realpath(d))
            self.assertTrue((d / "config.json").exists(), "the child was handed the run's config")

    def test_strict_mcp_config_gives_the_child_a_home_of_its_own(self):
        """--strict-mcp-config means only the servers given: the global config's servers, skills and plugins must not
        leak in, so the child runs under a home of its own. Without the flag the caller's home is kept."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "text", "part": {"text": "ok"}}])
            got = run(self.env(d), ["-p", "x", "--output-format", "json", "--strict-mcp-config"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            home = (d / "home.txt").read_text()
            self.assertNotEqual(home, os.environ["HOME"])
            self.assertFalse(pathlib.Path(home).exists(), "the scratch home is taken away again")
            got = run(self.env(d), ["-p", "x", "--output-format", "json"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            self.assertEqual((d / "home.txt").read_text(), os.environ["HOME"])

    def test_runs_side_by_side_on_a_cold_store_all_start(self):
        """opencode 2.4.1 sets up its data store on its first start; a second start on the same cold store meanwhile
        dies with "Standalone server exited before reporting readiness" (measured: four at once on a fresh home, three
        died; on the warm home all four ran). The skill trials run four at a time on a fresh runner, and three of their
        sixteen died that way in 3.7 s with no turn (QA 45316072080). The fake does what the real one did."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            home = d / "home"
            home.mkdir()
            fake(d, "opencode", (
                'store="$HOME/.local/share/opencode"\n'
                'if [ ! -f "$store/opencode.db" ]; then\n'
                '  mkdir -p "$store"\n'
                '  if ! mkdir "$store/.setting-up" 2>/dev/null; then\n'
                '    printf \'{"type":"error","error":{"message":"Standalone server exited before reporting readiness"}}\\n\'\n'
                '    exit 1\n'
                '  fi\n'
                '  sleep 1; : > "$store/opencode.db"; rmdir "$store/.setting-up"\n'
                'fi\n'
                'printf \'{"type":"text","part":{"text":"ok"}}\\n\'\n'))
            full = dict(os.environ, **self.env(d), HOME=str(home))
            full.pop("XDG_DATA_HOME", None)
            argv = [sys.executable, str(SCRIPT), "-p", "x", "--output-format", "json"]
            runs = [subprocess.Popen(argv, env=full, cwd=str(d), stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                     text=True) for _ in range(4)]
            answers = [(r.wait(timeout=60), *r.communicate()) for r in runs]
            for code, out, err in answers:
                self.assertEqual(code, 0, f"{out}\n{err}")
                self.assertEqual(json.loads(out.strip().splitlines()[-1])["result"], "ok")


    def test_runs_side_by_side_in_one_folder_each_get_their_own_servers(self):
        """The gate's slice runs three clients at once from one checkout, each with its own node's MCP server. A config
        written into that shared folder is another run's (or gone, once the run that wrote it ends): the gate's agents
        came up with no MCP tool at all and every task was set down as infrastructure (PR agent checks 45328727914,
        "No fetch/browser/MCP browsing tool is present in the tool set at all"). Each run carries its own config, and
        nothing of a run is written into the folder it shares."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            fake(d, "opencode", (
                'sleep 1\n'
                'cfg="${OPENCODE_CONFIG:-opencode.json}"\n'
                'seen=$(python3 -c \'import json,sys; print(",".join(sorted(json.load(open(sys.argv[1])).get("mcp",{}).get("servers",{}))))\' "$cfg" 2>/dev/null)\n'
                'printf \'{"type":"text","part":{"text":"%s"}}\\n\' "$seen"\n'))
            runs = []
            for name in ("first", "second", "third"):
                mcp = d / f"{name}.mcp.json"
                mcp.write_text(json.dumps({"mcpServers": {name: {"command": "/x/unb", "args": ["mcp"]}}}))
                full = dict(os.environ, **self.env(d))
                argv = [sys.executable, str(SCRIPT), "-p", "x", "--output-format", "json", "--strict-mcp-config", "--mcp-config", str(mcp)]
                runs.append((name, subprocess.Popen(argv, env=full, cwd=str(d), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)))
            for name, r in runs:
                out, err = r.communicate(timeout=60)
                self.assertEqual(r.returncode, 0, err)
                self.assertEqual(json.loads(out.strip().splitlines()[-1])["result"], name, f"the {name} run saw another's servers")
            self.assertFalse((d / "opencode.json").exists(), "nothing of a run is left in the shared folder")

    def test_each_run_asks_through_a_server_of_its_own(self):
        """opencode 2.x serves every run on the machine from one background service unless told otherwise, and a run
        then gets what that service holds. Each run asks through a private server (`--standalone`)."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "text", "part": {"text": "ok"}}])
            got = run(self.env(d), ["-p", "x", "--output-format", "json"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            self.assertIn("--standalone", self.argv(d))

    def test_a_closed_allow_list_closes_code_mode(self):
        """2.x's wildcard deny does not take the execute tool away: a session allowed only Skill still had Code Mode
        (measured on 2.4.1: it ran JS and called search()). A closed set names it, so the only tools are the named
        ones."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            self.fake_opencode(d, [{"type": "text", "part": {"text": "ok"}}])
            got = run(self.env(d), ["-p", "x", "--output-format", "json", "--allowedTools", "Skill"], cwd=d)
            self.assertEqual(got.returncode, 0, got.stderr)
            rules = json.loads((d / "config.json").read_text())["permissions"]
            self.assertIn({"action": "execute", "resource": "*", "effect": "deny"}, rules)

    def test_the_wrapper_is_not_the_claude_cli_it_should_exec(self):
        """The gate bank execs its CLAUDE_BIN for every run, and that may now be this wrapper. In claude mode it must
        fall back to the pinned CLI rather than exec itself forever."""
        got = run({"CLAUDE_BIN": str(SCRIPT)}, ["-p", "x", "--output-format", "json"])
        self.assertEqual(got.returncode, 127, got.stderr)
        self.assertIn("tools/claude-cli", got.stderr, "the pinned CLI is named, not the wrapper")
        self.assertNotIn("RecursionError", got.stderr)


if __name__ == "__main__":
    unittest.main()
