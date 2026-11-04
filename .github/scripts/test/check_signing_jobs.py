"""The signing keys sit in jobs of their own (release-check.yml runs this; external security review round 3,
2026-11-04).

- release.yml has no trigger a pull request can fire.
- Every job, in any workflow, that names a signing key runs in the `release` environment, installs nothing (no action
  but checkout and the artifact actions; no `npm install`/`npm ci`/`pip install`/`setup-*`; no script but the signing
  scripts), and only release.yml and updates.yml have such jobs.

    python3 .github/scripts/test/check_signing_jobs.py [workflows folder]
"""

import pathlib
import re
import sys

import yaml

KEYS = ("UNBROWSE_RELEASE_KEY", "UNBROWSE_TARGETS_KEY", "UNBROWSE_TIMESTAMP_KEY")
ALLOWED_ACTIONS = ("actions/checkout@", "actions/download-artifact@", "actions/upload-artifact@")
INSTALLS = re.compile(r"\b(npm\s+(install|ci|i)\b|pnpm\s+install|yarn(\s+install)?\b|pip3?\s+install|python3?\s+-m\s+pip|cargo\s+install|apt(-get)?\s+install|brew\s+install|curl\b|wget\b)")
SIGNERS = {"release.yml", "updates.yml"}
# A signing job runs the signing scripts, which use Node's built-in crypto and the system's tar, and nothing else from
# the repository: a packing script runs package managers.
SCRIPTS = re.compile(r"\b(sh|bash|zsh|python3?|node)\s+(\S+)")
SIGNING_SCRIPTS = (".github/scripts/sign-manifest.mjs", ".github/scripts/updates.mjs")


def problems(folder: pathlib.Path) -> list[str]:
    bad = []
    release = yaml.safe_load((folder / "release.yml").read_text())
    on = release.get(True, release.get("on"))
    if any(t in ("pull_request", "pull_request_target") for t in on):
        bad.append("release.yml runs for a pull request: it holds the signing keys")
    for wf in sorted(folder.glob("*.yml")):
        doc = yaml.safe_load(wf.read_text()) or {}
        for name, job in (doc.get("jobs") or {}).items():
            text = yaml.safe_dump(job)
            if not any(k in text for k in KEYS):
                continue
            where = f"{wf.name}: job {name}"
            if wf.name not in SIGNERS:
                bad.append(f"{where} names a signing key: only the release and update metadata jobs may")
            if job.get("environment") != "release":
                bad.append(f"{where} reads a signing key outside the release environment")
            for step in job.get("steps", []):
                uses = step.get("uses")
                if uses and not uses.startswith(ALLOWED_ACTIONS):
                    bad.append(f"{where} uses {uses} beside a signing key")
                run = step.get("run", "")
                if run and INSTALLS.search(run):
                    bad.append(f"{where} installs something beside a signing key: {INSTALLS.search(run).group(0)}")
                for _, script in SCRIPTS.findall(run or ""):
                    if script not in SIGNING_SCRIPTS:
                        bad.append(f"{where} runs {script} beside a signing key")
    return bad


if __name__ == "__main__":
    folder = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ".github/workflows")
    found = problems(folder)
    for p in found:
        print(p, file=sys.stderr)
    if found:
        sys.exit(1)
    print("SIGNING_KEYS_IN_JOBS_OF_THEIR_OWN")
