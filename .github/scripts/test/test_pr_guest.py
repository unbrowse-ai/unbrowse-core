import base64
import hashlib
import importlib.util
import io
import os
import stat
import subprocess
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch


spec = importlib.util.spec_from_file_location(
    "pr_guest", Path(__file__).resolve().parents[2] / "qa" / "pr_guest.py"
)
guest = importlib.util.module_from_spec(spec)
spec.loader.exec_module(guest)


class PrGuestTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = Path(directory.name)
        self.build = self.directory / "build"
        self.build.mkdir()
        self.archive = self.directory / "node-build.tar"

    def archive_with(self, extra=None):
        with tarfile.open(self.archive, "w") as archive:
            for program, name in guest.PROGRAMS.items():
                payload = program.encode()
                member = tarfile.TarInfo(name)
                member.size = len(payload)
                member.mode = 0o7777
                archive.addfile(member, io.BytesIO(payload))
            if extra:
                archive.addfile(extra, io.BytesIO(b"x" * extra.size))
        return hashlib.sha256(self.archive.read_bytes()).hexdigest()

    def test_copies_only_the_known_plain_executables_with_fixed_modes(self):
        extra = tarfile.TarInfo("unbrowse-node/window/zig-out/untrusted-script")
        extra.size = 1
        digest = self.archive_with(extra)
        guest.unpack_build(self.archive, digest, self.build)
        files = {item.relative_to(self.build).as_posix() for item in self.build.rglob("*") if item.is_file()}
        self.assertEqual(files, {"unbrowse-node", "unb", "agent-browser", "window/unbrowse-window"})
        self.assertEqual(stat.S_IMODE((self.build / "window").stat().st_mode), 0o755)
        for name in files:
            installed = self.build / name
            self.assertEqual(installed.read_text(), installed.name)
            self.assertEqual(stat.S_IMODE(installed.stat().st_mode), 0o555)

    def test_refuses_a_symlink_and_a_path_outside_the_build(self):
        symlink = tarfile.TarInfo("linked")
        symlink.type = tarfile.SYMTYPE
        symlink.linkname = str(self.directory / "outside")
        for extra in (symlink, tarfile.TarInfo("../outside"), tarfile.TarInfo("/outside")):
            with self.subTest(name=extra.name), tempfile.TemporaryDirectory(dir=self.directory) as build:
                with self.assertRaisesRegex(ValueError, "unsafe member"):
                    guest.unpack_build(self.archive, self.archive_with(extra), Path(build))
        self.assertFalse((self.directory / "outside").exists())

    def test_refuses_an_inconsistent_digest_and_duplicate_program(self):
        member = tarfile.TarInfo(guest.PROGRAMS["unb"])
        member.size = 1
        digest = self.archive_with(member)
        with self.assertRaisesRegex(ValueError, "digest differs"):
            guest.unpack_build(self.archive, "0" * 64, self.build)
        self.assertEqual(list(self.build.iterdir()), [])
        with self.assertRaisesRegex(ValueError, "invalid build member for unb"):
            guest.unpack_build(self.archive, digest, self.build)

    def test_sudo_and_guest_environments_use_an_allowlist(self):
        runner_env = {
            "OPENAI_API_KEY": "provider-fixture",
            "OPENCODE_CHATGPT_GITHUB_JOB_TOKEN": "job-fixture",
            "ACTIONS_ID_TOKEN_REQUEST_TOKEN": "identity-fixture",
            "GITHUB_ENV": "/runner/commands",
            "PATH": "/runner/bin",
            "UNBROWSE_NODE": "http://127.0.0.1:17830",
        }
        with patch.dict(os.environ, runner_env, clear=True):
            command = guest.user_switch(self.directory, self.build)
        self.assertEqual(command[:6], ["/usr/bin/sudo", "-n", "-u", "nobody", "/usr/bin/env", "-i"])
        env = dict(item.split("=", 1) for item in command[6:])
        self.assertEqual(env["HOME"], str(self.directory))
        self.assertEqual(env["QA_WINDOW"], str(self.build / "window/unbrowse-window"))
        self.assertEqual(env["UNBROWSE_NODE"], runner_env["UNBROWSE_NODE"])
        self.assertEqual(env["PATH"], f"{self.directory.parent / 'kit'}:{guest.GUEST_PATH}")
        self.assertFalse((set(runner_env) - {"PATH", "UNBROWSE_NODE"}) & env.keys())

    def test_qa_uses_fixed_guest_mcp_commands_and_rejects_invalid_keys(self):
        token = "unb_" + "a" * 48
        config = guest.qa_mcp_config(self.directory, 17830, token)["mcpServers"]
        self.assertEqual(set(config), {"unbrowse", "qa"})
        for server in config.values():
            self.assertEqual(server["args"][:4], ["-I", str(Path(guest.__file__)), "run", str(self.directory)])
            self.assertEqual(server["env"]["UNBROWSE_NODE"], "http://127.0.0.1:17830")
            self.assertEqual(server["env"]["UNBROWSE_AGENT_TOKEN"], token)
            self.assertEqual(server["env"]["UNBROWSE_HOME"], str(self.directory / "guest/node"))
        self.assertEqual(config["unbrowse"]["args"][4:], ["unb", "mcp"])
        self.assertEqual(config["qa"]["args"][4:], ["qa_tools"])
        for invalid in ("missing", token + "\nGITHUB_ENV=/runner/commands", "unb_abc"):
            with self.assertRaisesRegex(ValueError, "valid agent key"):
                guest.qa_mcp_config(self.directory, 17830, invalid)

    def test_screenshots_allow_only_regular_png_files_in_the_qa_tree(self):
        shots = self.directory / "shots"
        shots.mkdir()
        steps = shots / "steps"
        steps.mkdir()
        good = steps / "check.png"
        good.write_bytes(guest.PNG + b"image")
        (shots / "link.png").symlink_to(good)
        os.mkfifo(shots / "pipe.png")
        (shots / "text.png").write_text("not a PNG")
        self.assertEqual(guest.read_picture(shots, "steps/check.png"), good.read_bytes())
        for name in ("../private.png", "/tmp/any.png", "link.png", "pipe.png", "text.png"):
            with self.subTest(name=name), self.assertRaises((ValueError, OSError)):
                guest.read_picture(shots, name)
        steps.rename(shots / "hidden")
        steps.symlink_to(shots / "hidden", target_is_directory=True)
        with self.assertRaises(OSError):
            guest.read_picture(shots, "steps/check.png")

    def test_window_mcp_attaches_only_a_screenshot_from_the_guest(self):
        shots = self.directory / "shots"
        steps = shots / "steps"
        steps.mkdir(parents=True)
        picture = steps / "005-window-onboarding.png"
        picture.write_bytes(guest.PNG + b"fixture")
        outside = self.directory / "outside.png"
        outside.write_bytes(picture.read_bytes())
        linked = steps / "link.png"
        linked.symlink_to(outside)
        call = {"method": "tools/call", "params": {"name": "window", "arguments": {"action": "shot"}}}

        def reply_for(text):
            return {"result": {"content": [{"type": "text", "text": text}], "isError": False}}

        for text in (f"the window is open; picture (now): {picture}", f"done: click:Next; picture: {picture}"):
            with self.subTest(text=text):
                reply = reply_for(text)
                guest.attach_window_picture(call, reply, shots, set())
                self.assertEqual(reply["result"]["content"], [
                    {"type": "text", "text": text},
                    {"type": "image", "mimeType": "image/png",
                     "data": base64.b64encode(picture.read_bytes()).decode("ascii")},
                ])

        for name in (outside, linked):
            with self.subTest(name=name):
                reply = reply_for(f"the window is open; picture (now): {name}")
                guest.attach_window_picture(call, reply, shots, set())
                self.assertEqual(len(reply["result"]["content"]), 1)
        for method, tool, text in (
            ("tools/call", "terminal", f"done; picture: {picture}"),
            ("tools/call", "window", f"the window will be pictured in 20 s, at {picture}: carry on"),
            ("tools/list", "window", f"done; picture: {picture}"),
        ):
            request = {"method": method, "params": {"name": tool}}
            reply = reply_for(text)
            guest.attach_window_picture(request, reply, shots, set())
            self.assertEqual(len(reply["result"]["content"]), 1)

    def test_a_delayed_window_picture_can_be_read_after_it_is_drawn(self):
        shots = self.directory / "shots"
        steps = shots / "steps"
        steps.mkdir(parents=True)
        picture = steps / "007-window-owner.png"
        tool = {"method": "tools/call", "params": {"name": "window"}}
        scheduled = set()
        reply = {"result": {"content": [{"type": "text", "text":
            f"the window will be pictured in 20 s, at {picture}: carry on, then read that path's name in your note"}]}}
        guest.attach_window_picture(tool, reply, shots, scheduled)
        self.assertEqual(len(reply["result"]["content"]), 1)
        self.assertEqual(scheduled, {str(picture)})
        request = {**tool, "id": 7, "params": {"name": "window", "arguments": {"path": str(picture)}}}
        self.assertTrue(guest.read_scheduled_picture(request, shots, scheduled)["result"]["isError"])

        picture.write_bytes(guest.PNG + b"owner's window")
        outcome = guest.read_scheduled_picture(request, shots, scheduled)["result"]
        self.assertFalse(outcome["isError"])
        self.assertEqual(base64.b64decode(outcome["content"][1]["data"]), picture.read_bytes())

        other = steps / "008-window-unrequested.png"
        other.write_bytes(picture.read_bytes())
        request["params"]["arguments"]["path"] = str(other)
        self.assertTrue(guest.read_scheduled_picture(request, shots, scheduled)["result"]["isError"])
        request["params"]["arguments"]["path"] = str(picture)
        picture.unlink()
        picture.symlink_to(other)
        self.assertTrue(guest.read_scheduled_picture(request, shots, scheduled)["result"]["isError"])

    def test_actions_archive_accepts_only_the_expected_payload(self):
        incoming = self.directory / "incoming"
        incoming.mkdir()
        blob = incoming / "artifact.zip"
        output = self.directory / "node-build.tar"
        with zipfile.ZipFile(blob, "w") as archive:
            archive.writestr("node-build.tar", b"build bytes")
        guest.take_artifact(incoming, "node-build.tar", output)
        self.assertEqual(output.read_bytes(), b"build bytes")
        self.assertEqual(stat.S_IMODE(output.stat().st_mode), 0o600)
        with zipfile.ZipFile(blob, "a") as archive:
            archive.writestr("../outside", b"unexpected")
        with self.assertRaisesRegex(ValueError, "contain only"):
            guest.take_artifact(incoming, "node-build.tar", self.directory / "invalid")
        self.assertFalse((self.directory / "outside").exists())

    def test_skill_project_contains_only_regular_skill_descriptions(self):
        with tarfile.open(self.archive, "w") as tar:
            for path in ("skills/alpha/SKILL.md", "skills/alpha/run.sh", "skills/alpha/opencode.json"):
                member = tarfile.TarInfo(path)
                member.size = 1
                tar.addfile(member, io.BytesIO(b"a"))
        guest.take_skills(self.archive, self.build)
        self.assertEqual([p.relative_to(self.build).as_posix() for p in self.build.rglob("*")],
                         ["alpha", "alpha/SKILL.md"])
        with tarfile.open(self.archive, "w") as tar:
            member = tarfile.TarInfo("skills/beta/SKILL.md")
            member.type = tarfile.SYMTYPE
            member.linkname = "alpha/SKILL.md"
            tar.addfile(member)
        with self.assertRaisesRegex(ValueError, "bounded regular file"):
            guest.take_skills(self.archive, self.build)

    def test_gate_launch_count_reads_the_selected_guard_as_the_guest(self):
        guard = self.directory / "guest/gate-17810/guard.log"
        guard.parent.mkdir(parents=True)
        guard.write_text(
            "chrome_headless_launch started\n"
            "chrome_headed_launch\n"
            "chrome_headless_launch_failed\n"
            "other chrome_headless_launch\n"
        )
        with patch.object(guest, "checked_scratch", return_value=self.directory), patch.object(
            guest, "user_switch", return_value=[]
        ) as user_switch:
            self.assertEqual(guest.gate_launch_count(self.directory, 17810), "2")
            user_switch.assert_called_with(self.directory / "guest", self.build)
            guard.unlink()
            with self.assertRaises(subprocess.CalledProcessError):
                guest.gate_launch_count(self.directory, 17810)

    def test_gate_diagnostics_read_only_the_selected_guest_node_log(self):
        output = self.directory / "node.log"
        with patch.object(guest, "checked_scratch", return_value=self.directory), patch.object(
            guest.subprocess, "check_output", return_value=b"key unb_" + b"a" * 48 + b"\n"
        ) as command:
            guest.copy_node_log(self.directory, output, gate_port=17810)
            self.assertEqual(command.call_args.args[0][-4:], [
                "/usr/bin/tail", "-c", "8388608", str(self.directory / "guest/gate-17810/node.log"),
            ])
            self.assertEqual(output.read_text(), "key [redacted]\n")
            with self.assertRaisesRegex(ValueError, "leave room"):
                guest.copy_node_log(self.directory, output, gate_port=7788)
            self.assertEqual(command.call_count, 1)

    def test_gate_mcp_adapter_uses_the_home_for_its_loopback_port(self):
        mock_python = self.directory / "python3"
        mock_python.write_text('#!/bin/sh\nprintf "%s\\n" "$UNBROWSE_HOME" "$@"\n')
        mock_python.chmod(0o755)
        adapter = Path(guest.__file__).with_name("pr_gate_unb.sh")
        env = {
            "PATH": str(self.directory),
            "PR_GUEST": "/private/tmp/test",
            "PR_GUEST_LAUNCHER": str(Path(guest.__file__)),
            "UNBROWSE_NODE": "http://127.0.0.1:17810",
        }
        result = subprocess.run(["/bin/sh", str(adapter), "mcp"], env=env, check=True, capture_output=True, text=True)
        self.assertEqual(result.stdout.splitlines(), [
            "/private/tmp/test/guest/gate-17810/home/node", "-I", env["PR_GUEST_LAUNCHER"],
            "run", "/private/tmp/test", "unb", "mcp",
        ])
        env["UNBROWSE_NODE"] = "https://example.org:17810"
        result = subprocess.run(["/bin/sh", str(adapter), "mcp"], env=env, capture_output=True)
        self.assertEqual(result.returncode, 2)

    def test_guest_kit_remains_readable_when_the_runner_uses_a_private_umask(self):
        previous = os.umask(0o077)
        try:
            kit = guest.guest_kit(self.directory)
        finally:
            os.umask(previous)
        self.assertEqual(stat.S_IMODE(kit.stat().st_mode), 0o755)


if __name__ == "__main__":
    unittest.main()
