"""The updated QA runner (UNB-300): judge any commit's node by the same tasks and the same scoring.

The runner and its task list (tasks.json, beside this file) live apart from the code under test: they come from the
runner's own checkout, the node from the commit asked about, so an old commit is judged exactly as a new one is.

  python3 -I qa-runner/qa_runner.py local --ref <commit|branch> --out DIR [--bins DIR] [--ids a,b] [--jobs 2]
      builds the node at that commit (git archive into a cache folder, then cargo; or --bins: a folder holding a debug
      unbrowse-node, unb and agent-browser already built from it), starts a scratch node, runs each task with the local
      `claude` CLI as the client and as the judge, and writes DIR/results.jsonl, DIR/report.md, DIR/summary.json.
  python3 -I qa-runner/qa_runner.py prepare|judges --dir D ...      CI's split, as run_gate.py's (qa-runner.yml)
  python3 -I qa-runner/qa_runner.py collect --dir D --out results.jsonl
  python3 -I qa-runner/qa_runner.py report --results results.jsonl --md report.md --summary summary.json

Each task ends in one class:
  right     the node's tools answered, the judge found the check met, and no rule below lowered it
  wrong     the judge found the check unmet, the agent failed, timed out or left the task unfinished, or a rule
            lowered a right answer: `{session}` in the answer, a route whose own site or path is `{session}`, or a
            second value that still needed the browser on a task that asks for it browserless
  blocked   the agent reported a wall (bot, login, paywall, geo): never right
  infra     the model did not finish, the MCP did not connect, the judge gave no verdict, or the answer was not the node's (a tool other than
            the node's ran, or it answered with no call to the node)
  not_run   no result for the task
Only `right` is right. Every result records whether the answer came from the node's tools (on_node, node_calls,
other_tools). The rules can only lower a verdict, never raise one. Exit 0 only when every task is right.
"""
import argparse
import concurrent.futures as cf
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, os.path.join(ROOT, "test-banks", "gate"))
import run_gate as rg  # noqa: E402  (the gate's client, judge and first reading, from the runner's own checkout)
import answer_source  # noqa: E402  (whose answer it is, and the mask: the gate's own reader)

TASKS = os.path.join(HERE, "tasks.json")
MASK = answer_source.MASK
CLASSES = ("right", "wrong", "blocked", "infra", "not_run")
CACHE = os.path.expanduser(os.environ.get("QA_RUNNER_CACHE", "~/.cache/unbrowse-qa-runner"))


def load_tasks(path=TASKS, ids=None):
    with open(path) as f:
        tasks = json.load(f)["tasks"]
    if not ids:
        return tasks
    want = set(ids.split(","))
    missing = want - {t["id"] for t in tasks}
    if missing:
        raise SystemExit("unknown QA tasks: " + ", ".join(sorted(missing)))
    return [t for t in tasks if t["id"] in want]


ROUTE_HOWS = answer_source.ROUTE_HOWS
node_replies = answer_source.node_replies


def properties(res, lines):
    """What the runner reads for itself, beside the judge: where the answer came from and the mask rules."""
    trace = res.get("trace") or []
    unb = answer_source.node_calls(trace)
    other = sorted({c["tool"] for c in trace if not c["tool"].startswith(answer_source.NODE_TOOL)
                    and c["tool"] not in answer_source.LOADS_TOOLS})
    replies = node_replies(lines)
    answered = answer_source.answered_values(replies)
    found = " ".join(answer_source.masks(res.get("answer"), replies))
    return {
        "on_node": not answer_source.off_node(trace),
        "node_calls": len(unb),
        "other_tools": other,
        "answer_mask": "answer_mask" in found,
        "reply_mask": "reply_mask" in found,
        "by_route": any(r.get("json") and r.get("how") in ROUTE_HOWS and r.get("ok") is True for r in replies),
        "route_mask": "route_mask" in found,
        "browser_last": answered[-1]["browser"] if answered else None,
        "values_answered": len(answered),
        "replies": replies[-12:],
    }


def classify(res, task):
    """The task's class, and why. `res` carries the gate's outcome; the rules here only ever lower it."""
    outcome, p = res.get("outcome"), res.get("props") or {}
    if outcome is None:
        return "not_run", []
    if outcome in ("infra", "error") or not p.get("on_node"):
        return "infra", [res.get("fail_reason") or ("off_node" if not p.get("on_node") else outcome)]
    if outcome == "set_aside":
        return "blocked", ["the agent reported a wall"]
    lowered = []
    if p.get("answer_mask"):
        lowered.append("answer_mask: the answer says {session} where a value of the site's stood")
    if p.get("reply_mask"):
        lowered.append("reply_mask: the node's own answer says {session} where a value of the site's stood")
    if p.get("route_mask"):
        lowered.append("route_mask: a route's own site or path is {session}")
    if task.get("answer_by_route") and not p.get("by_route"):
        lowered.append("no_route: no route answered; the node gave a page to read, not the site's call")
    if task.get("second_value_browserless"):
        if task.get("repeat_search"):
            reason = res.get("second_value_problem", "missing evidence for the requested queries")
        else:
            reason = answer_source.browserless_second(p.get("values_answered") or 0, p.get("browser_last"))
        if reason:
            lowered.append("browser: " + reason)
    if outcome == "right" and not lowered:
        return "right", []
    return "wrong", ([outcome] if outcome != "right" else []) + lowered


def finish(res, task, lines):
    res["props"] = properties(res, lines)
    res["class"], res["why_class"] = classify(res, task)
    res["expect"] = task.get("expect")
    return res


def _args(a):
    """The namespace run_gate's argv builders read."""
    return argparse.Namespace(claude=a.claude, model=a.model, judge_model=a.judge_model, max_steps=a.max_steps,
                              max_turns=a.max_turns, build=a.build, bank=a.tasks, out=getattr(a, "out", None),
                              per=getattr(a, "per", 12), mcp=getattr(a, "mcp", None), dir=getattr(a, "dir", None),
                              ids=getattr(a, "ids", None), slice=None)


# CI: run_gate.py's split, on this runner's tasks. The models run in the workflow's credential steps between them.

def cmd_prepare(a):
    args = _args(a)
    args.browser_pairs = a.browser_pairs
    if a.ids:
        selected = load_tasks(a.tasks, a.ids)
        needed = {task.get("after") or task["id"] for task in selected}
        args.ids = ",".join(sorted(needed | {task["id"] for task in selected}))
    return rg.cmd_prepare(args)


def cmd_judges(a):
    return rg.cmd_judges(_args(a))


def cmd_collect(a):
    tasks = {t["id"]: t for t in load_tasks(a.tasks)}
    cold_launches = {}
    with open(a.out, "a") as f:
        for res, stem in rg.collected(a.dir, require_cold_browser=a.browser_pairs):
            if a.browser_pairs and res.get("phase") == "cold":
                cold_launches[res["id"]] = res.get("chrome_launches")
            if a.browser_pairs and res.get("phase") == "warm" and res["outcome"] not in ("infra", "error", "set_aside"):
                launches = rg._chrome_launches(os.path.join(os.path.dirname(stem), "chrome-launches.txt"))
                if launches is None or cold_launches.get(res.get("after")) is None:
                    res.update(outcome="infra", fail_reason="the paired Chrome launch evidence is missing")
                elif launches and res["outcome"] == "right":
                    res.update(outcome="warm_browsed", fail_reason=f"warm wave launched Chrome {launches} time(s)")
            finish(res, tasks[res["id"]], rg._read_lines(stem + ".out"))
            f.write(json.dumps(res) + "\n")
    return 0


# Local: build or take the node, start a scratch node, run each task with the local claude CLI.

def git(*argv, cwd=ROOT):
    return subprocess.run(["git", *argv], cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


def build(sha):
    """A debug node and browser built from `sha`, in a cache folder; their folder. Dependencies' build output is shared
    across commits (one CARGO_TARGET_DIR per workspace), each commit's binaries copied out under bin/<sha>."""
    bins = os.path.join(CACHE, "bin", sha)
    if all(os.path.exists(os.path.join(bins, b)) for b in ("debug/unbrowse-node", "debug/unb", "debug/agent-browser")):
        return os.path.join(bins, "debug")
    src = os.path.join(CACHE, "src", sha)
    if not os.path.isdir(src):
        os.makedirs(src + ".part", exist_ok=True)
        archive = subprocess.Popen(["git", "archive", sha], cwd=ROOT, stdout=subprocess.PIPE)
        subprocess.run(["tar", "-x", "-C", src + ".part"], stdin=archive.stdout, check=True)
        if archive.wait() != 0:
            raise SystemExit(f"git archive {sha} failed")
        os.rename(src + ".part", src)
    if not os.path.isdir(os.path.join(src, "unbrowse-node", "vendor")):
        subprocess.run(["sh", "scripts/apply-tls-patch.sh"], cwd=os.path.join(src, "unbrowse-node"), check=True)
    env = dict(os.environ)
    env["CARGO_TARGET_DIR"] = os.path.join(CACHE, "target", "browser")
    subprocess.run(["cargo", "build", "--locked", "--manifest-path", "unbrowse-browser/cli/Cargo.toml"], cwd=src, env=env,
                   check=True)
    browser = os.path.join(env["CARGO_TARGET_DIR"], "debug", "agent-browser")
    env["CARGO_TARGET_DIR"] = os.path.join(CACHE, "target", "node")
    subprocess.run(["cargo", "build", "--locked", "--manifest-path", "unbrowse-node/Cargo.toml", "--bin", "unbrowse-node",
                    "--bin", "unb"], cwd=src, env=env, check=True)
    os.makedirs(os.path.join(bins, "debug"), exist_ok=True)
    for b in (browser, os.path.join(env["CARGO_TARGET_DIR"], "debug", "unbrowse-node"),
              os.path.join(env["CARGO_TARGET_DIR"], "debug", "unb")):
        shutil.copy2(b, os.path.join(bins, "debug"))
    return os.path.join(bins, "debug")


def scratch_script(sha, out):
    """The commit's own scratch-node.sh (its settings format is that build's); the runner's where it has none."""
    path = os.path.join(out, "scratch-node.sh")
    try:
        with open(path, "w") as f:
            f.write(git("show", f"{sha}:test-banks/popular-sites/scratch-node.sh") + "\n")
        return path, "the commit's"
    except subprocess.CalledProcessError:
        shutil.copy2(os.path.join(ROOT, "test-banks", "popular-sites", "scratch-node.sh"), path)
        return path, "the runner's (the commit has none)"


def has_stdio_mcp(unb_source):
    """Whether the commit's `unb` serves the MCP on stdio (`unb mcp`, from #586 on 16 Nov 2026). Before it, agents reached
    the node's own MCP over HTTP at <node>/mcp with the agent key as a bearer (`unbrowse connect`), and so does the run."""
    return 'Some("mcp")' in unb_source


def mcp_config(unb, stdio, node, token):
    if stdio:
        return {"mcpServers": {"unbrowse": {"command": unb, "args": ["mcp"],
                                            "env": {"UNBROWSE_NODE": node, "UNBROWSE_AGENT_TOKEN": token}}}}
    return {"mcpServers": {"unbrowse": {"type": "http", "url": f"{node}/mcp",
                                        "headers": {"Authorization": f"Bearer {token}"}}}}


def start_node(script, bins, folder, port, stdio=True):
    env = dict(os.environ, NODE=os.path.join(bins, "unbrowse-node"), BROWSER_PROGRAM=os.path.join(bins, "agent-browser"),
               PORT=str(port), RUST_MIN_STACK=os.environ.get("RUST_MIN_STACK", "16777216"))
    runners = os.path.join(ROOT, "test-banks", "popular-sites", "scratch-node.sh")
    with open(folder + ".log", "w") as log:
        try:
            subprocess.run(["sh", script, folder], env=env, check=True, stdout=log, stderr=subprocess.STDOUT)
        except subprocess.CalledProcessError:
            # A commit's own script can be broken at that commit (40c12c79e's, run 45430286912): the runner's, once.
            if os.path.samefile(script, runners):
                raise
            print(f"the commit's scratch-node.sh failed (see {folder}.log): the runner's is used", flush=True)
            try:
                with open(os.path.join(folder, "node.pid")) as f:
                    os.kill(int(f.read().strip()), 15)
            except (OSError, ValueError):
                pass
            time.sleep(3)
            shutil.rmtree(folder, ignore_errors=True)
            subprocess.run(["sh", runners, folder], env=env, check=True, stdout=log, stderr=subprocess.STDOUT)
    with open(os.path.join(folder, "token")) as f:
        token = f.read().strip()
    os.remove(os.path.join(folder, "token"))
    mcp = os.path.join(folder, "mcp.json")
    with open(mcp, "w") as f:
        json.dump(mcp_config(os.path.join(bins, "unb"), stdio, f"http://127.0.0.1:{port}", token), f)
    os.chmod(mcp, 0o600)
    with open(os.path.join(folder, "node.pid")) as f:
        return mcp, int(f.read().strip())


def run_task(task, a, mcp, raw_dir):
    t0 = time.time()
    lines, err, timed_out = rg.run_claude([a.claude] + rg.client_argv(a, task, mcp), a.timeout)
    with open(os.path.join(raw_dir, hashlib.sha1(task["id"].encode()).hexdigest()[:12] + ".jsonl"), "w") as f:
        f.write("\n".join(lines) + "\n")
    res = rg.client_result(task, a, lines, err, timed_out, time.time() - t0)
    res["outcome"] = rg.first_outcome(res)
    if res["outcome"] is None:
        jlines, _, _ = rg.run_claude([a.claude] + rg.judge_argv(a, task, res), 300)
        res["outcome"] = rg.judged_outcome(res, *rg.read_verdict(jlines))
    finish(res, task, lines)
    with rg.LOCK, open(a.out_results, "a") as f:
        f.write(json.dumps(res) + "\n")
    print(f"{res['class']:8} {res['outcome']:18} {task['id']:40} {res['wall_s']:6.0f}s node_calls="
          f"{res['props']['node_calls']} {'; '.join(res['why_class'])}", flush=True)
    return res


def previous_results(folder, identity):
    results = os.path.join(folder, "results.jsonl")
    if not os.path.isfile(results) or not os.path.getsize(results):
        return {}
    try:
        with open(os.path.join(folder, "run.json")) as file:
            previous = json.load(file)
    except (OSError, ValueError) as exc:
        raise SystemExit("existing QA results have no readable run identity") from exc
    if not isinstance(previous, dict) or any(previous.get(key) != value for key, value in identity.items()):
        raise SystemExit("existing QA results belong to a different build or runner configuration")
    rows = {}
    with open(results) as file:
        for line in file:
            if not line.strip():
                continue
            row = json.loads(line)
            if row.get("node_build") != identity["build"]:
                raise SystemExit("existing QA results include a different build")
            rows[row["id"]] = row
    return rows


def binaries_identity(bins):
    hashes = {}
    for name in ("unbrowse-node", "unb", "agent-browser"):
        digest = hashlib.sha256()
        with open(os.path.join(bins, name), "rb") as file:
            for chunk in iter(lambda: file.read(1 << 20), b""):
                digest.update(chunk)
        hashes[name] = digest.hexdigest()
    return hashes


def cmd_local(a):
    os.makedirs(a.out, exist_ok=True)
    sha = git("rev-parse", "--verify", a.ref + "^{commit}")
    bins = os.path.abspath(a.bins) if a.bins else build(sha)
    for b in ("unbrowse-node", "unb", "agent-browser"):
        if not os.access(os.path.join(bins, b), os.X_OK):
            raise SystemExit(f"no {b} in {bins}")
    a.build = f"{sha} debug ({'given: ' + bins if a.bins else 'built by the runner'})"
    a.out_results = os.path.join(a.out, "results.jsonl")
    with open(a.tasks, "rb") as file:
        manifest = hashlib.sha256(file.read()).hexdigest()
    identity = {"sha": sha, "runner": git("rev-parse", "HEAD"), "build": a.build, "tasks_sha256": manifest,
                "binaries_sha256": binaries_identity(bins),
                "model": a.model, "judge_model": a.judge_model, "max_steps": a.max_steps, "max_turns": a.max_turns}
    done = previous_results(a.out, identity)
    script, whose = scratch_script(sha, a.out)
    if "has none" in whose:
        os.environ["SETTINGS_V"] = ""  # a node from before its own script read settings with no format version
    stdio = has_stdio_mcp(git("show", f"{sha}:unbrowse-node/app/src/bin/unb.rs"))
    with open(os.path.join(a.out, "run.json"), "w") as f:
        json.dump(dict(identity, ref=a.ref, bins=bins, scratch_node=whose, at=time.strftime("%Y-%m-%dT%H:%M:%S%z")), f, indent=1)
    todo = [t for t in load_tasks(a.tasks, a.ids) if t["id"] not in done or done[t["id"]].get("class") == "infra"]
    raw = os.path.join(a.out, "raw")
    os.makedirs(raw, exist_ok=True)
    print(f"runner {git('rev-parse', '--short', 'HEAD')} judging {sha[:12]} ({a.ref}); {len(todo)} task(s); "
          f"scratch-node.sh: {whose}", flush=True)
    for r, start in enumerate(range(0, len(todo), a.per)):
        folder = tempfile.mkdtemp(prefix=f"qr{r}-", dir="/tmp")
        mcp, pid = start_node(script, bins, folder, a.port + 2 * r, stdio)
        try:
            with cf.ThreadPoolExecutor(a.jobs) as ex:
                for f in cf.as_completed([ex.submit(run_task, t, a, mcp, raw) for t in todo[start:start + a.per]]):
                    f.result()
        finally:
            try:
                os.kill(pid, 15)
            except OSError:
                pass
    return cmd_report(argparse.Namespace(results=a.out_results, tasks=a.tasks, ids=a.ids,
                                         md=os.path.join(a.out, "report.md"),
                                         summary=os.path.join(a.out, "summary.json"), build=a.build))


def cmd_mcp_json(a):
    """Writes the client's MCP config for one scratch node, the way that commit's agents reach it."""
    with open(a.unb_source) as f:
        stdio = has_stdio_mcp(f.read())
    with open(a.token_file) as f:
        token = f.read().strip()
    with open(a.out, "w") as f:
        json.dump(mcp_config(a.unb, stdio, a.node, token), f)
    os.chmod(a.out, 0o600)
    print("stdio (unb mcp)" if stdio else "http (<node>/mcp: this commit's unb has no mcp)")
    return 0


def cmd_report(a):
    tasks = load_tasks(a.tasks, a.ids)
    res = rg.load_results(a.results) if os.path.exists(a.results) else {}
    rows, counts = [], {c: 0 for c in CLASSES}
    for t in tasks:
        r = res.get(t["id"]) or {}
        if r and "class" not in r:
            finish(r, t, [])
        cls = r.get("class", "not_run")
        counts[cls] += 1
        p = r.get("props") or {}
        exp = (t.get("expect") or {}).get("class") or []
        ans = r.get("answer") if isinstance(r.get("answer"), dict) else {}
        rows.append({"id": t["id"], "class": cls, "outcome": r.get("outcome"), "why": r.get("why_class") or [],
                     "judge": (r.get("judge") or {}).get("why"), "on_node": p.get("on_node", False),
                     "node_calls": p.get("node_calls", 0), "other_tools": p.get("other_tools", []),
                     "answer_mask": p.get("answer_mask"), "reply_mask": p.get("reply_mask"),
                     "route_mask": p.get("route_mask"), "by_route": p.get("by_route"),
                     "values_answered": p.get("values_answered"), "browser_last": p.get("browser_last"), "expected": exp, "as_expected": cls in exp if exp else None,
                     "because": (t.get("expect") or {}).get("because"), "steve_msg": (t.get("expect") or {}).get("steve_msg"),
                     "answer": str(ans.get("answer") or "")[:300], "wall_s": r.get("wall_s")})
    build = getattr(a, "build", None) or next((r.get("node_build") for r in res.values() if r.get("node_build")), "")
    summary = {"build": build, "tasks": len(tasks), "counts": counts, "all_right": bool(tasks) and counts["right"] == len(tasks),
               "unexpected": [x["id"] for x in rows if x["as_expected"] is False], "rows": rows}
    lines = [f"QA runner on {build or '(build not recorded)'}", "",
             " · ".join(f"{c} {counts[c]}" for c in CLASSES) + f" (of {len(tasks)})", "",
             "| task | class | gate outcome | node's tools | why | expected (Steve / #919) | as expected |",
             "|---|---|---|---|---|---|---|"]
    for x in rows:
        node = ("yes, %d call(s)" % x["node_calls"]) if x["on_node"] else ("no" + (": " + ", ".join(x["other_tools"])
                                                                               if x["other_tools"] else ""))
        why = "; ".join(x["why"]) or (x["judge"] or "")
        lines.append(f"| {x['id']} | **{x['class']}** | {x['outcome'] or '-'} | {node} | {why[:140].replace('|', '/')} | "
                     f"{'/'.join(x['expected']) or '-'} | {'' if x['as_expected'] is None else ('yes' if x['as_expected'] else '**no**')} |")
    text = "\n".join(lines) + "\n"
    print(text)
    if a.md:
        with open(a.md, "w") as f:
            f.write(text)
    if a.summary:
        with open(a.summary, "w") as f:
            json.dump(summary, f, indent=1)
    print(("QA_RUNNER_ALL_RIGHT" if summary["all_right"] else "QA_RUNNER_NOT_ALL_RIGHT") + " " +
          " ".join(f"{c}={counts[c]}" for c in CLASSES) + f" unexpected={len(summary['unexpected'])}")
    return 0 if summary["all_right"] else 3


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    lo = sub.add_parser("local")
    lo.add_argument("--ref", required=True)
    lo.add_argument("--out", required=True)
    lo.add_argument("--bins", help="a folder with a debug unbrowse-node, unb and agent-browser built from --ref")
    lo.add_argument("--jobs", type=int, default=2)
    lo.add_argument("--per", type=int, default=12, help="tasks per fresh scratch node")
    lo.add_argument("--port", type=int, default=17910)
    lo.add_argument("--timeout", type=int, default=1200)
    pr = sub.add_parser("prepare")
    pr.add_argument("--dir", required=True)
    pr.add_argument("--mcp", action="append", required=True)
    pr.add_argument("--per", type=int, default=12)
    jd = sub.add_parser("judges")
    jd.add_argument("--dir", required=True)
    co = sub.add_parser("collect")
    co.add_argument("--dir", required=True)
    co.add_argument("--out", required=True)
    mj = sub.add_parser("mcp-json")
    mj.add_argument("--unb", required=True)
    mj.add_argument("--unb-source", required=True, help="the commit's unbrowse-node/app/src/bin/unb.rs")
    mj.add_argument("--node", required=True)
    mj.add_argument("--token-file", required=True)
    mj.add_argument("--out", required=True)
    rp = sub.add_parser("report")
    rp.add_argument("--results", required=True)
    rp.add_argument("--md")
    rp.add_argument("--summary")
    rp.add_argument("--build")
    for p in (lo, pr, jd, co, rp):
        p.add_argument("--tasks", default=TASKS)
    for p in (pr, co):
        p.add_argument("--browser-pairs", action="store_true", help="apply the slice's Chrome launch rules to paired tasks")
    for p in (lo, pr, rp):
        p.add_argument("--ids")
    for p in (lo, pr, jd):
        p.add_argument("--claude", default="claude")
        p.add_argument("--model", default="sonnet")
        p.add_argument("--judge-model", default="sonnet")
        p.add_argument("--max-steps", type=int, default=25)
        p.add_argument("--max-turns", type=int, default=40)
        p.add_argument("--build", default="")
    a = ap.parse_args(argv)
    return {"local": cmd_local, "prepare": cmd_prepare, "judges": cmd_judges, "collect": cmd_collect,
            "report": cmd_report, "mcp-json": cmd_mcp_json}[a.cmd](a)


if __name__ == "__main__":
    sys.exit(main())
