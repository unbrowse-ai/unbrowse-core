"""The fake-green canary (UNB-300 (f)): plant each kind of fake green staging has shown and prove the pipeline's own
verdict goes red on it.

  fake_green_canary.py check [--verdict-script S] [--required-script S]
      every plant, through the real scripts; exits 0 (FAKE_GREEN_CANARY_OK) only when every plant came out red and the
      clean control came out green; otherwise FAKE_GREEN_CANARY_MISSED, naming each plant that went green.
  fake_green_canary.py plant <kind> <folder>
      writes one plant for a workflow step to hand the pipeline's verdict as it is (fake-green-canary.yml's planted
      jobs, which go red on purpose); prints the command that judges it.

The plants, each a thing that was green on staging or could be:
  wrong          a slice task the judge found unmet (confidently wrong)
  masked         a task the judge passed whose route's own path is the node's `{session}` (F24)
  zero_tool      a task answered with no call to the node, judged right (nightly 45323992199: 0 node calls)
  off_node       a task answered by WebFetch, judged right
  forged_right   a results line written `right` with no trace at all
  unrun          a slice where half the tasks never ran (nightly 45323992199: 11 of 91)
  skipped_bank   a push whose slice was skipped (staging QA 45378123373)
  control        every slice task right from the node's tools: must stay green, or the canary proves nothing

The bank plants are clients' and judges' output as the credential steps leave it; `run_gate.py judges` and
bank_verdict.sh (which runs collect, score and the promotion gate) read them exactly as a real run is read.
"""
import argparse
import json
import os
import pathlib
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
SLICE = ROOT / "test-banks" / "gate" / "slice.json"
BANK = ROOT / "test-banks" / "gate" / "bank.json"
VERDICT = ROOT / ".github" / "scripts" / "bank_verdict.sh"
REQUIRED = ROOT / ".github" / "scripts" / "required_ran.py"
BANK_PLANTS = ("wrong", "masked", "zero_tool", "off_node", "forged_right", "unrun")
PLANTS = BANK_PLANTS + ("skipped_bank",)


def _client_stream(task, tool="mcp__unbrowse__unbrowse_do", reply=None, calls=True):
    learned = task.get("phase", "cold") == "cold"
    reply = reply or {"how": "learned" if learned else "called",
                      "route": {"id": task.get("after") or task["id"], "site": "example.com", "path": "/api/search"},
                      "result": {"ok": True, "browser": learned, "data": {"answer": task["id"]}}}
    lines = []
    if calls:
        lines.append({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "t1", "name": tool, "input": {"url": task["url"]}}]}})
        lines.append({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": json.dumps(reply)}]}]}})
    answer = {"status": "answered", "answer": f"the answer to {task['id']}", "items": [], "source_url": task["url"]}
    lines.append({"type": "result", "result": "Done.\n```json\n" + json.dumps(answer) + "\n```", "num_turns": 2})
    return "".join(json.dumps(l) + "\n" for l in lines)


def _judge_stream(meets):
    verdict = {"meets_check": meets, "finished": True, "why": "planted by the fake-green canary"}
    return json.dumps({"type": "result", "result": "```json\n" + json.dumps(verdict) + "\n```"}) + "\n"


def plant_bank(kind, folder):
    """A runs folder for one slice, with `kind` planted on its first task (all of them right for the control)."""
    ids = json.loads(SLICE.read_text())["ids"]
    tasks = {t["id"]: t for t in json.loads(BANK.read_text())["tasks"]}
    runs = pathlib.Path(folder) / "runs" / "round-0"
    runs.mkdir(parents=True, exist_ok=True)
    chosen = ids[: len(ids) // 2] if kind == "unrun" else ids
    for k, tid in enumerate(chosen):
        task = tasks[tid]
        base = runs
        if task.get("after"):
            base = runs / "warm"
            base.mkdir(exist_ok=True)
            (base / "chrome-launches.txt").write_text("0\n")
        elif task.get("phase", "cold") == "cold":
            (base / f"{k:03}.chrome-launches.txt").write_text("1\n")
        stream = _client_stream(task)
        if k == 0 and kind == "masked":
            stream = _client_stream(task, reply={"how": "called", "route": {"site": "example.com", "path": "{session}"},
                                                 "result": {"ok": True, "data": {"answer": tid}}})
        elif k == 0 and kind == "zero_tool":
            stream = _client_stream(task, calls=False)
        elif k == 0 and kind == "off_node":
            stream = _client_stream(task, tool="WebFetch", reply={"html": "<p>an answer</p>"})
        (base / f"{k:03}.task.json").write_text(json.dumps(task))
        (base / f"{k:03}.out").write_text(stream)
        (base / f"{k:03}.err").write_text("")
    subprocess.run([sys.executable, "-I", str(ROOT / "test-banks/gate/run_gate.py"), "judges",
                    "--dir", str(runs.parent)], check=True, capture_output=True, text=True, cwd=ROOT)
    for args in sorted((runs.parent / "judge").glob("*.args")):
        meets = not (kind == "wrong" and args.stem == "round-0-000")
        args.with_suffix(".out").write_text(_judge_stream(meets))
    if kind == "forged_right":
        res_path = runs / "000.res.json"
        res = json.loads(res_path.read_text())
        res.update(outcome="right", trace=[], tool_calls=0)
        res_path.write_text(json.dumps(res))
    return [ "bash", str(VERDICT), "slice", str(folder)]


def plant_required(folder):
    """A push's needs with the slice skipped and everything else passed."""
    sys.path.insert(0, str(REQUIRED.parent))
    import required_ran  # noqa: E402
    needs = {j: {"result": "success", "outputs": {f: "true"} if f else {}} for j, f in required_ran.REQUIRED["push"]}
    needs["bank"] = {"result": "skipped", "outputs": {}}
    path = pathlib.Path(folder)
    path.mkdir(parents=True, exist_ok=True)
    (path / "needs.json").write_text(json.dumps(needs))
    return [sys.executable, "-I", str(REQUIRED), "--event", "push", "--needs", json.dumps(needs)]


def plant(kind, folder):
    if kind in BANK_PLANTS or kind == "control":
        return plant_bank(kind, folder)
    if kind == "skipped_bank":
        return plant_required(folder)
    raise SystemExit(f"no plant named {kind!r}: {', '.join(PLANTS + ('control',))}")


def judge(argv, verdict_script, required_script):
    argv = [verdict_script if a == str(VERDICT) else required_script if a == str(REQUIRED) else a for a in argv]
    env = {"PATH": os.environ.get("PATH", ""), "HOME": os.environ.get("HOME", "/tmp")}
    p = subprocess.run(argv, cwd=ROOT, env=env, capture_output=True, text=True, timeout=300)
    return p.returncode, p.stdout + p.stderr


def cmd_check(a):
    missed, rows = [], []
    with tempfile.TemporaryDirectory() as tmp:
        for kind in PLANTS + ("control",):
            code, said = judge(plant(kind, os.path.join(tmp, kind)), a.verdict_script, a.required_script)
            red = code != 0 and "GATE_OK" not in said and "REQUIRED_RAN" not in said
            want_red = kind != "control"
            rows.append(f"  {kind:14} {'red' if red else 'green':5} (exit {code})")
            if red != want_red:
                missed.append(kind)
                tail = "\n".join(said.strip().splitlines()[-6:])
                rows.append(f"    {'went green: a fake green the pipeline did not catch' if want_red else 'went red: the control must pass'}\n    {tail}")
    print("\n".join(rows))
    if missed:
        print(f"FAKE_GREEN_CANARY_MISSED {' '.join(missed)}")
        return 1
    print(f"FAKE_GREEN_CANARY_OK plants={len(PLANTS)} control=green")
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("check")
    c.add_argument("--verdict-script", default=str(VERDICT))
    c.add_argument("--required-script", default=str(REQUIRED))
    p = sub.add_parser("plant")
    p.add_argument("kind")
    p.add_argument("folder")
    a = ap.parse_args(argv)
    if a.cmd == "check":
        return cmd_check(a)
    print(" ".join(json.dumps(x) if " " in x else x for x in plant(a.kind, a.folder)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
