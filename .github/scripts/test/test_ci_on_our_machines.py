"""CI runs on Lewis's two machines, by system, and only the checks a pull request needs (Lewis, 30 Nov 2026).

Pull-request CI runs on Gitea (CLAUDE.md, "unbrowse-core: pull requests are on Gitea"). Its Linux jobs go to the Steam
Machine's runner slots and its macOS jobs to Lewis's Mac: a job naming any other label waits for a runner that never
comes, and holds its run open (Builds on Windows, 29 Nov 2026, run 40332). The contracts' forge tests, the route-coin
Quint spec and the papers' byte-copy check left pull-request CI on 30 Nov 2026: they were about 106 of the run's 184
runner-minutes (run 40713) and are run by hand when the contracts, the spec or the papers change.
"""
import pathlib
import re
import unittest

import yaml

CI = pathlib.Path(__file__).resolve().parents[2] / "workflows" / "ci.yml"
WORKFLOWS = CI.parent

# Linux jobs run on Boat VMs (boat-small, boat, boat-large, boat-xlarge) or core-routed CI_LINUX_* (Boat/Steam failover);
# macOS jobs route through vars.MAC_RUNNER (Lewis's Mac); Windows jobs run only when vars.WINDOWS_RUNNER is set (UNB-343).
LINUX_RUNNERS = {
    "boat-small", "boat", "boat-large", "boat-xlarge",
    "core-ci-linux",
}
ROUTED_LINUX = re.compile(
    r"^\$\{\{ fromJSON\(\(github\.repository == 'unbrowse-ai/unbrowse-core' && vars\.CI_LINUX_(SMALL|MEDIUM|LARGE)\) \|\| '\"(boat-small|boat|boat-large)\"'\) \}\}$"
)
ROUTED_MAC = "${{ vars.MAC_RUNNER && fromJSON(vars.MAC_RUNNER) || 'macos-15' }}"
OPT_IN_WINDOWS = "${{ fromJSON(vars.WINDOWS_RUNNER) }}"
MAC = {ROUTED_MAC, "core-ci-mac"}
PLACED = re.compile(r"^\$\{\{ fromJSON\(needs\.place\.outputs(?:\.\w+|\[format\('\w+\{0\}', matrix\.\w+\)\])\) \}\}$")
RAW_GH = re.compile(r"^(ubuntu-|macos-|windows-)")


def runners(job):
    """Every runs-on a job can take: its own, or each matrix row's `runner` when runs-on reads matrix.runner."""
    runs_on = job.get("runs-on")
    if isinstance(runs_on, str) and "matrix.runner" in runs_on:
        return [row.get("runner") for row in job["strategy"]["matrix"]["include"]]
    return [runs_on]


class OurMachinesTest(unittest.TestCase):
    def setUp(self):
        self.jobs = yaml.safe_load(CI.read_text())["jobs"]

    def test_every_job_runs_on_the_steam_machine_or_the_mac(self):
        for name, job in self.jobs.items():
            for runner in runners(job):
                ok = runner in (LINUX_RUNNERS | MAC) or bool(ROUTED_LINUX.match(str(runner)))
                self.assertTrue(ok, f"{name} runs on {runner}, which is not a Boat/Steam-routed Linux or Mac runner")

    def test_no_pr_or_staging_push_workflow_asks_for_github_hosted_runners(self):
        # UNB-343 (Lewis, 5 Dec 2026): PR and staging-push workflows must never ask for raw GitHub-hosted
        # ubuntu-*/macos-*/windows-* runners that fail under a GitHub billing lock.
        for path in sorted(WORKFLOWS.glob("*.y*ml")):
            doc = yaml.safe_load(path.read_text()) or {}
            on = doc.get("on", doc.get(True)) or {}
            triggers = {on: None} if isinstance(on, str) else ({k: None for k in on} if isinstance(on, list) else dict(on))
            runs_on_pr = "pull_request" in triggers or "pull_request_review" in triggers
            push_cfg = triggers.get("push")
            if "push" not in triggers:
                runs_on_staging = False
            elif not isinstance(push_cfg, dict):
                runs_on_staging = True
            elif "branches" in push_cfg:
                runs_on_staging = "staging" in (push_cfg.get("branches") or [])
            else:
                runs_on_staging = "tags" not in push_cfg
            if not (runs_on_pr or runs_on_staging):
                continue
            for jname, job in (doc.get("jobs") or {}).items():
                if "uses" in job and job.get("runs-on") is None:
                    continue
                for r in runners(job):
                    rs = str(r)
                    self.assertNotRegex(rs, RAW_GH, f"{path.name}:{jname} asks for raw GitHub-hosted runner {rs}")
                    allowed = (
                        bool(ROUTED_LINUX.match(rs))
                        or bool(PLACED.match(rs))
                        or rs == ROUTED_MAC
                        or (rs == OPT_IN_WINDOWS and "vars.WINDOWS_RUNNER != ''" in str(job.get("if", "")))
                    )
                    self.assertTrue(allowed, f"{path.name}:{jname} uses unrouted runner {rs!r} on PR/staging push")

    def test_the_contracts_the_spec_and_the_papers_copy_are_not_pull_request_checks(self):
        names = {str(job.get("name", key)) for key, job in self.jobs.items()}
        self.assertFalse({n for n in names if n.startswith(("Settlement contracts", "Route-coin spec", "Papers"))}, names)
        runs = "\n".join(str(step.get("run", "")) for job in self.jobs.values() for step in job.get("steps", []))
        for gone in ("forge test", "spec/coins/check.sh", "papers/sync.py", "papers/params_check.py"):
            self.assertNotIn(gone, runs)

    def test_the_workflow_and_script_checks_stay(self):
        runs = [str(step.get("run", "")) for step in self.jobs["scripts"]["steps"]]
        for kept in ("check-pinned-actions.py", "check_signing_jobs.py", "updates.mjs root-check",
                     "unittest discover -s .github/scripts/test", "cmp CLAUDE.md AGENTS.md"):
            self.assertTrue(any(kept in run for run in runs), kept)


if __name__ == "__main__":
    unittest.main()
