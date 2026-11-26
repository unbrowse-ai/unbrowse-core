import io
import json
import runpy
import tempfile
import unittest
from pathlib import Path

report = runpy.run_path(str(Path(__file__).with_name("pr_qa_report.py")))
last_result, save, verdict = (report[name] for name in ("last_result", "save", "verdict"))


class PRQAReport(unittest.TestCase):
    def test_the_model_reply_yields_the_expected_report_files(self):
        with tempfile.TemporaryDirectory() as scratch:
            directory = Path(scratch)
            events = directory / "events.jsonl"
            checks = json.dumps({"pass": True, "checks": [
                {"n": 4, "result": "fail", "note": "The browser returned an error.",
                 "shot": "/test/check-04.png"},
                {"n": 2, "result": "pass"},
            ]})
            events.write_text(json.dumps({"type": "result", "is_error": False,
                                          "result": f"Finished.\n```json\n{checks}\n```"}) + "\n")
            save(events, [2, 4], directory)
            result = json.loads((directory / "qa-verdict.json").read_text())
            self.assertFalse(result["pass"])
            self.assertEqual([check["n"] for check in result["checks"]], [2, 4])
            self.assertEqual(result["checks"][1]["shot"], "/test/check-04.png")
            self.assertIn("The browser returned an error.", (directory / "qa-report.md").read_text())

    def test_partial_and_duplicate_verdicts_fail(self):
        pass1 = {"n": 1, "result": "pass"}
        for checks in ([pass1], [pass1, pass1], [pass1, {"n": 5, "result": "pass"}],
                       [pass1, {"n": 2, "result": "blocked"}]):
            with self.subTest(checks=checks), self.assertRaises(ValueError):
                verdict(json.dumps({"checks": checks}), [1, 2])

    def test_a_verdict_note_can_quote_backticks(self):
        note = "The page returned ```text\nempty\n``` in its response."
        result = json.dumps({"checks": [{"n": 4, "result": "blocked", "note": note}]})
        parsed = verdict(f"The check is complete.\n```json\n{result}\n```", [4])
        self.assertEqual(parsed["checks"][0]["note"], note)

    def test_a_refused_session_does_not_leave_a_verdict(self):
        event = {"type": "result", "is_error": True, "result": "{\"checks\":[]}"}
        with self.assertRaisesRegex(ValueError, "successful result"):
            last_result(io.StringIO(json.dumps(event)))


if __name__ == "__main__":
    unittest.main()
