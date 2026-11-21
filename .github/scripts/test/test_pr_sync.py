import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import pr_sync  # noqa: E402

REPO = "owner/repo"


def sh(cwd, *args):
    return subprocess.run(["git", *pr_sync.IDENTITY, *args], cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


def write(root, path, text):
    p = Path(root, path)
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text)


class Repo:
    """A bare remote with staging, and a clone to work in, as the workflow's checkout is."""

    def __init__(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.remote = os.path.join(self.tmp.name, "remote.git")
        self.seed = os.path.join(self.tmp.name, "seed")
        self.clone = os.path.join(self.tmp.name, "clone")
        subprocess.run(["git", "init", "-q", "--bare", "-b", "staging", self.remote], check=True)
        subprocess.run(["git", "clone", "-q", self.remote, self.seed], check=True, capture_output=True)
        sh(self.seed, "checkout", "-q", "-b", "staging")
        write(self.seed, "a.txt", "one\ntwo\nthree\n")
        write(self.seed, "b.txt", "b\n")
        self.commit("base")
        sh(self.seed, "push", "-q", "origin", "staging")
        subprocess.run(["git", "clone", "-q", self.remote, self.clone], check=True, capture_output=True)

    def commit(self, msg):
        sh(self.seed, "add", "-A")
        sh(self.seed, "commit", "-q", "-m", msg)
        return sh(self.seed, "rev-parse", "HEAD")

    def branch(self, name, files):
        sh(self.seed, "checkout", "-q", "-b", name, "staging")
        for path, text in files.items():
            if text is None:
                os.remove(os.path.join(self.seed, path))
            else:
                write(self.seed, path, text)
        self.commit(name)
        sh(self.seed, "push", "-q", "origin", name)
        sh(self.seed, "checkout", "-q", "staging")

    def land_on_staging(self, files):
        sh(self.seed, "checkout", "-q", "staging")
        for path, text in files.items():
            if text is None:
                os.remove(os.path.join(self.seed, path))
            else:
                write(self.seed, path, text)
        sha = self.commit("staging moves")
        sh(self.seed, "push", "-q", "origin", "staging")
        return sha

    def remote_sha(self, ref):
        return sh(self.remote, "rev-parse", f"refs/heads/{ref}")


def pr(number, ref, **kw):
    return {"number": number, "state": "open", "draft": kw.get("draft", False), "labels": [{"name": n} for n in kw.get("labels", [])],
            "head": {"ref": ref, "repo": {"full_name": kw.get("repo", REPO)}}}


class PrSyncTest(unittest.TestCase):
    def setUp(self):
        self.r = Repo()
        self.addCleanup(self.r.tmp.cleanup)

    def plan(self, prs, push=True):
        return {x["number"]: x for x in pr_sync.plan(self.r.clone, prs, REPO, "staging", self.r.remote if push else None)}

    def test_a_branch_that_holds_staging_is_left_alone(self):
        self.r.branch("fresh", {"c.txt": "c\n"})
        before = self.r.remote_sha("fresh")
        self.assertEqual(self.plan([pr(1, "fresh")])[1]["state"], "fresh")
        self.assertEqual(self.r.remote_sha("fresh"), before)

    def test_a_clean_merge_is_pushed_as_a_merge_never_a_rewrite(self):
        self.r.branch("feature", {"c.txt": "c\n"})
        old = self.r.remote_sha("feature")
        staging = self.r.land_on_staging({"b.txt": "b2\n"})
        got = self.plan([pr(2, "feature")])[2]
        self.assertEqual(got["state"], "merged")
        new = self.r.remote_sha("feature")
        self.assertEqual(new, got["sha"])
        parents = sh(self.r.remote, "rev-list", "--parents", "-n", "1", new).split()[1:]
        self.assertEqual(parents, [old, staging], "the old head stays first: nothing of the branch is rewritten")

    def test_without_a_remote_nothing_is_pushed(self):
        self.r.branch("feature", {"c.txt": "c\n"})
        old = self.r.remote_sha("feature")
        self.r.land_on_staging({"b.txt": "b2\n"})
        self.assertEqual(self.plan([pr(3, "feature")], push=False)[3]["state"], "merged")
        self.assertEqual(self.r.remote_sha("feature"), old)

    def test_drafts_forks_and_opted_out_branches_are_never_touched(self):
        for ref in ("draft", "fork", "optout"):
            self.r.branch(ref, {"c.txt": f"{ref}\n"})
        self.r.land_on_staging({"b.txt": "b2\n"})
        got = self.plan([pr(4, "draft", draft=True), pr(5, "fork", repo="someone/fork"), pr(6, "optout", labels=["no-sync"])])
        self.assertEqual(got, {})

    def test_both_sides_editing_a_line_goes_to_the_agent(self):
        self.r.branch("feature", {"a.txt": "one\nTWO-branch\nthree\n"})
        self.r.land_on_staging({"a.txt": "one\nTWO-staging\nthree\n"})
        got = self.plan([pr(7, "feature")])[7]
        self.assertEqual((got["state"], got["files"], got["agent"]), ("conflict", ["a.txt"], True))
        self.assertEqual(self.r.remote_sha("feature"), sh(self.r.clone, "rev-parse", "refs/pr-sync/7"), "a conflict pushes nothing")

    def test_a_file_one_side_deleted_is_a_persons_call(self):
        self.r.branch("feature", {"a.txt": "one\nTWO-branch\nthree\n"})
        self.r.land_on_staging({"a.txt": None})
        got = self.plan([pr(8, "feature")])[8]
        self.assertEqual((got["state"], got["agent"]), ("conflict", False))
        self.assertIn("a.txt", got["why"])

    def test_a_branch_that_moved_meanwhile_is_not_overwritten(self):
        self.r.branch("feature", {"c.txt": "c\n"})
        self.r.land_on_staging({"b.txt": "b2\n"})
        sh(self.r.clone, "fetch", "-q", "origin", "+refs/heads/feature:refs/pr-sync/9")
        stale = sh(self.r.clone, "rev-parse", "refs/pr-sync/9")
        sh(self.r.seed, "checkout", "-q", "feature")
        write(self.r.seed, "c.txt", "c2\n")
        moved = self.r.commit("author pushes")
        sh(self.r.seed, "push", "-q", "origin", "feature")
        sh(self.r.clone, "fetch", "-q", "origin")
        base = self.r.remote_sha("staging")
        got = pr_sync.try_merge(self.r.clone, "feature", stale, base, self.r.remote)
        self.assertEqual(got["state"], "push_refused")
        self.assertEqual(self.r.remote_sha("feature"), moved)

    def resolving(self):
        self.r.branch("feature", {"a.txt": "one\nTWO-branch\nthree\n", "c.txt": "c\n"})
        self.r.land_on_staging({"a.txt": "one\nTWO-staging\nthree\n", "b.txt": "b2\n"})
        got = self.plan([pr(10, "feature")])[10]
        files = pr_sync.start(self.r.clone, got["ref"], got["head"], got["base_sha"])
        self.assertEqual(files, ["a.txt"])
        self.assertIn("<<<<<<< ", Path(self.r.clone, "a.txt").read_text())
        return got, files

    def test_a_resolution_that_keeps_both_sides_is_verified_and_pushed(self):
        got, files = self.resolving()
        write(self.r.clone, "a.txt", "one\nTWO-branch\nTWO-staging\nthree\n")
        self.assertEqual(pr_sync.verify(self.r.clone, files), [])
        sha = pr_sync.finish(self.r.clone, "feature", files, self.r.remote)
        self.assertEqual(self.r.remote_sha("feature"), sha)
        parents = sh(self.r.remote, "rev-list", "--parents", "-n", "1", sha).split()[1:]
        self.assertEqual(parents, [got["head"], got["base_sha"]])
        self.assertEqual(sh(self.r.remote, "show", f"{sha}:b.txt"), "b2", "what staging merged cleanly comes along")
        self.assertIn("a.txt", sh(self.r.remote, "log", "-1", "--format=%B", sha))

    def test_a_marker_left_in_is_refused(self):
        _, files = self.resolving()
        write(self.r.clone, "a.txt", "one\n<<<<<<< HEAD\nTWO-branch\nthree\n")
        self.assertEqual(pr_sync.verify(self.r.clone, files), ["a.txt: a conflict marker is left"])

    def test_a_markdown_rule_is_not_a_marker(self):
        _, files = self.resolving()
        write(self.r.clone, "a.txt", "Title\n=======\none\n")
        self.assertEqual(pr_sync.verify(self.r.clone, files), [])

    def test_an_edit_outside_the_conflict_is_refused(self):
        _, files = self.resolving()
        write(self.r.clone, "a.txt", "one\nTWO\nthree\n")
        write(self.r.clone, "b.txt", "tampered\n")
        write(self.r.clone, "new.txt", "new\n")
        self.assertEqual(pr_sync.verify(self.r.clone, files), ["b.txt: changed, though it had no conflict", "new.txt: added"])

    def test_a_removed_conflict_file_is_refused(self):
        _, files = self.resolving()
        os.remove(os.path.join(self.r.clone, "a.txt"))
        self.assertEqual(pr_sync.verify(self.r.clone, files), ["a.txt: removed"])

    def test_the_summary_names_each_outcome(self):
        rows = [
            {"number": 1, "ref": "a", "state": "fresh"},
            {"number": 2, "ref": "b", "state": "merged", "sha": "0123456789abcdef"},
            {"number": 3, "ref": "c", "state": "conflict", "files": ["x"], "agent": True, "why": ""},
            {"number": 4, "ref": "d", "state": "conflict", "files": ["y"], "agent": False, "why": "a person resolves: y (UD)"},
        ]
        text = pr_sync.summary(rows)
        for want in ("already holds staging", "`0123456789ab`", "x (to the agent)", "y (a person resolves: y (UD))"):
            self.assertIn(want, text)

    def test_a_pull_request_a_person_holds_is_not_handed_to_the_agent_again(self):
        conflict = {"number": 1, "ref": "a", "head": "h", "base_sha": "b", "state": "conflict", "files": ["x"], "agent": True, "why": ""}
        self.assertEqual(pr_sync.handoff([conflict]), ([{"number": 1, "ref": "a", "head": "h", "base_sha": "b"}], [], []))
        self.assertEqual(pr_sync.handoff([{**conflict, "labels": ["needs-deconflict"]}]), ([], [], []), "no second spend, no second comment")
        person = {**conflict, "agent": False, "why": "a person resolves: x (UD)"}
        self.assertEqual(pr_sync.handoff([person]), ([], [{"number": 1, "files": ["x"], "why": "a person resolves: x (UD)"}], []))
        for state in ("fresh", "merged"):
            self.assertEqual(pr_sync.handoff([{"number": 2, "state": state, "labels": ["needs-deconflict"]}]), ([], [], [2]), "synced: the label goes")


if __name__ == "__main__":
    unittest.main()
