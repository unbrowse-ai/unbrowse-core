"""Every check a QA run requires ran on this commit and passed (UNB-300 (a)), or the run is red.

  required_ran.py --event <github.event_name> [--model true|false] --needs '<toJSON(needs)>'

qa.yml's last job runs this with `if: always()` and the results of every job it needs. A required job passes only
when its result is `success` and, for a job that can succeed without doing its work, when it says it did:

  qa       output ran=true    a Claude credential answered (without one the job warned and passed: F12)
  skills   output ran=true    the trigger sessions ran on this commit, not a pass remembered from another run
  bank     output ok=true     the gate's verdict was GATE_OK (bank_verdict.sh)

Skipped, cancelled, failed, missing, or a job that did not say it ran: not run, and not run is a fail. Staging's push
once reused its pull request's run and skipped the build, the MCP check, Claude QA and the slice, and the push was
green (staging QA 45378123373, 6443f6129): a check that did not run on the commit pushed is not a pass.

Prints REQUIRED_RAN, or REQUIRED_NOT_RAN with each job and why, and exits 1.
"""
import argparse
import json
import sys

# (job, the output that must be 'true', or None). By event: what the run must show for its conclusion to stand.
WITH_MODEL = [("build", None), ("check", None), ("qa", "ran"), ("skills", "ran"), ("coverage", None),
              ("bank", "ok"), ("report", None)]
REQUIRED = {
    "push": WITH_MODEL,
    # The nightly QA runs no slice: the whole bank runs nightly in gate-bank.yml, red on its own refusal.
    "schedule": [j for j in WITH_MODEL if j[0] != "bank"],
    "workflow_dispatch": WITH_MODEL,
}
WITHOUT_MODEL = [("build", None), ("check", None), ("coverage", None)]


def required(event, model=True):
    if event == "workflow_dispatch" and not model:
        return WITHOUT_MODEL
    return REQUIRED.get(event)


def problems(event, needs, model=True):
    want = required(event, model)
    if want is None:
        return [f"no required checks are named for the event {event!r}: nothing here can say this run is green"]
    out = []
    for job, flag in want:
        got = needs.get(job)
        if not isinstance(got, dict):
            out.append(f"{job}: not in this run")
            continue
        result = got.get("result")
        if result != "success":
            out.append(f"{job}: {result or 'no result'} (a check that did not pass on this commit is not a pass)")
            continue
        if flag and str((got.get("outputs") or {}).get(flag, "")).lower() != "true":
            out.append(f"{job}: succeeded without saying {flag}=true, so it did not do its work on this commit")
    return out


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--event", required=True)
    ap.add_argument("--model", default="true", help="workflow_dispatch's model input (empty on other events)")
    ap.add_argument("--needs", required=True, help="toJSON(needs)")
    a = ap.parse_args(argv)
    try:
        needs = json.loads(a.needs)
    except json.JSONDecodeError as e:
        print(f"::error::required_ran.py: the needs are not JSON: {e}")
        return 1
    model = str(a.model).lower() != "false"
    found = problems(a.event, needs if isinstance(needs, dict) else {}, model)
    names = ", ".join(j for j, _ in (required(a.event, model) or []))
    if found:
        for p in found:
            print(f"::error title=A required check did not run::{p}")
        print(f"REQUIRED_NOT_RAN event={a.event} required=[{names}] problems={len(found)}")
        return 1
    print(f"REQUIRED_RAN event={a.event} required=[{names}]")
    return 0


if __name__ == "__main__":
    sys.exit(main())
