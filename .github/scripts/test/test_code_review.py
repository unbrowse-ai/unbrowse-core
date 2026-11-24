"""code_review.py: one OpenCode answer becomes a GitHub review that lands only on lines the change touched.

The agent answers with one JSON object; everything here is the distance between that and a review a person reads —
where a finding may sit, what the check's last line says, and what a broken answer looks like.
"""
import io
import json
import os
import pathlib
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import code_review  # noqa: E402

DIFF = """diff --git a/app/src/lib.rs b/app/src/lib.rs
--- a/app/src/lib.rs
+++ b/app/src/lib.rs
@@ -10,2 +10,4 @@ fn main() {
 context ten
+added eleven
+added twelve
 context thirteen
@@ -40,1 +42,2 @@ fn other() {
-old line
+new line
diff --git a/docs/old.md b/docs/old.md
deleted file mode 100644
--- a/docs/old.md
+++ /dev/null
@@ -1,1 +0,0 @@
-gone
"""


def events(*texts, message="msg_1"):
    return "".join(
        json.dumps({"type": "text", "part": {"messageID": message, "text": t}}) + "\n" for t in texts
    ) + json.dumps({"type": "step_finish", "part": {"cost": 0.25}}) + "\n"


class Reading(unittest.TestCase):
    def test_the_last_message_is_the_answer_and_earlier_ones_are_not(self):
        lines = (json.dumps({"type": "text", "part": {"messageID": "m1", "text": "thinking out loud"}}) + "\n"
                 + json.dumps({"type": "text", "part": {"messageID": "m2", "text": '{"ok":'}}) + "\n"
                 + json.dumps({"type": "text", "part": {"messageID": "m2", "text": "true}"}}) + "\n")
        self.assertEqual(code_review.answer(lines.splitlines()), '{"ok":true}')

    def test_a_fenced_object_is_read_and_prose_around_it_is_dropped(self):
        self.assertEqual(code_review.object_in('Here:\n```json\n{"a": 1}\n```\nDone.'), {"a": 1})
        self.assertEqual(code_review.object_in('noise {"a": 2} noise'), {"a": 2})

    def test_an_answer_with_no_object_is_an_error_not_an_empty_review(self):
        with self.assertRaises(ValueError):
            code_review.object_in("I could not review this.")


class Placing(unittest.TestCase):
    def test_a_line_the_change_added_or_the_context_of_one_is_where_a_comment_may_go(self):
        paths, lines = code_review.changed_lines(DIFF)
        self.assertIn("app/src/lib.rs", paths)
        self.assertEqual(paths["app/src/lib.rs"], {11, 12, 42})
        self.assertIn(13, lines["app/src/lib.rs"])       # context, so a comment on a hunk's neighbour is accepted
        self.assertNotIn(10, paths["app/src/lib.rs"])    # context is not an added line
        self.assertNotIn("docs/old.md", lines)          # a deleted file has nowhere to put a comment

    def test_a_finding_is_placed_inline_at_a_touched_line_file_level_elsewhere_or_left_out(self):
        paths, lines = code_review.changed_lines(DIFF)
        where, path, number, severity, why = code_review.place({"severity": "important", "path": "app/src/lib.rs", "line": 11}, paths, lines, "pr")
        self.assertEqual((where, number, severity, why), ("inline", 11, "normal", None))
        where, _, number, _, _ = code_review.place({"severity": "nit", "path": "app/src/lib.rs", "line": 12}, paths, lines, "pr")
        self.assertEqual(where, "inline")
        self.assertEqual(code_review.place({"severity": "nit", "path": "app/src/lib.rs", "line": 99}, paths, lines, "pr")[0], "file")
        self.assertEqual(code_review.place({"severity": "nit", "path": "README.md", "line": 3}, paths, lines, "pr")[0], "body")
        self.assertIsNone(code_review.place({"severity": "urgent", "path": "app/src/lib.rs", "line": 11}, paths, lines, "pr")[0])

    def test_a_path_the_agent_prefixed_with_pr_is_read_as_the_repository_s(self):
        paths, lines = code_review.changed_lines(DIFF)
        self.assertEqual(code_review.place({"severity": "nit", "path": "pr/app/src/lib.rs", "line": 11}, paths, lines, "pr")[0], "inline")


class TheReview(unittest.TestCase):
    def run_it(self, answer, diff=DIFF):
        with tempfile.TemporaryDirectory() as d:
            events_file = pathlib.Path(d, "events.jsonl")
            diff_file = pathlib.Path(d, "review.diff")
            out = pathlib.Path(d, "out")
            events_file.write_text(events(answer))
            diff_file.write_text(diff)
            output = pathlib.Path(d, "github-output")
            with mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(output)}), redirect_stdout(io.StringIO()):
                code_review.main(["--events", str(events_file), "--diff", str(diff_file), "--pr", "12",
                                  "--head", "abc123def456", "--tree", "pr", "--out", str(out)])
            return {p.name: p.read_text() for p in out.iterdir()}, output.read_text()

    def test_findings_land_inline_and_the_check_s_line_is_claude_ship_s(self):
        answer = json.dumps({"summary": "It adds a line.", "findings": [
            {"severity": "important", "path": "app/src/lib.rs", "line": 11, "title": "Off by one", "body": "eleven is twelve", "why": "read it"},
            {"severity": "nit", "path": "app/src/lib.rs", "line": 99, "title": "Almost", "body": "no line", "why": ""},
            {"severity": "pre-existing", "path": "README.md", "line": 1, "title": "Elsewhere", "body": "untouched file", "why": ""},
        ]})
        files, out = self.run_it(answer)
        review = json.loads(files["review.json"])
        self.assertEqual(review["event"], "COMMENT")
        self.assertEqual([c["line"] for c in review["comments"]], [11])
        self.assertIn("🔴 Important", review["comments"][0]["body"])
        self.assertIn("Why this was flagged", review["comments"][0]["body"])
        self.assertIn("app/src/lib.rs:99", review["body"])
        self.assertIn("README.md", review["body"])
        check = files["check.md"].strip().splitlines()[-1]
        self.assertEqual(json.loads(check.split("<!-- bughunter-severity: ")[1].rsplit(" -->")[0]),
                         {"normal": 1, "nit": 1, "pre_existing": 1})
        self.assertEqual(json.loads(files["findings.json"])["counts"]["normal"], 1)
        self.assertIn("ok=true", out)
        self.assertIn("important=1", out)

    def test_no_findings_is_a_review_that_says_so_with_a_zero_line(self):
        files, _ = self.run_it(json.dumps({"summary": "Sound.", "findings": []}))
        self.assertIn("No findings", files["review.json"])
        self.assertEqual(json.loads(files["check.md"].split("<!-- bughunter-severity: ")[1].rsplit(" -->")[0]),
                         {"normal": 0, "nit": 0, "pre_existing": 0})

    def test_an_agent_the_model_refused_says_why_in_the_review(self):
        # The events opencode 2.4.1 wrote for a refused key (captured 24 Nov 2026): no text, one error event. The
        # review said "the agent answered nothing" (run 45384485836) with the reason in the file it had just read.
        refused = (json.dumps({"type": "step_start", "sessionID": "ses_1", "part": {"type": "step-start"}}) + "\n"
                   + json.dumps({"type": "error", "sessionID": "ses_1", "error": {
                       "type": "provider.auth", "message": "Reconnect OpenCode Console to continue.", "status": 401}})
                   + "\n")
        self.assertEqual(code_review.errors(refused.splitlines()), ["Reconnect OpenCode Console to continue."])
        with tempfile.TemporaryDirectory() as d:
            ev, df, out, gh = (pathlib.Path(d, n) for n in ("events.jsonl", "review.diff", "out", "gh"))
            ev.write_text(refused)
            df.write_text(DIFF)
            with mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(gh)}), redirect_stdout(io.StringIO()):
                code_review.main(["--events", str(ev), "--diff", str(df), "--pr", "12", "--head", "abc123def456",
                                  "--out", str(out)])
            review = json.loads(pathlib.Path(out, "review.json").read_text())
            self.assertIn("Reconnect OpenCode Console to continue.", review["body"])
            self.assertIn("Reconnect OpenCode Console", gh.read_text())

    def test_an_answer_that_is_not_json_still_leaves_a_review_and_a_pass(self):
        files, out = self.run_it("I think it is fine?")
        self.assertIn("could not be read", files["review.json"])
        self.assertEqual(json.loads(files["review.json"])["comments"], [])
        self.assertIn("ok=false", out)
        self.assertEqual(json.loads(files["findings.json"])["findings"], [])


if __name__ == "__main__":
    unittest.main()
