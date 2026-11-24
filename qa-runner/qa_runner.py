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
  infra     the MCP never connected, the judge gave no verdict, or the answer was not the node's (a tool other than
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

TASKS = os.path.join(HERE, "tasks.json")
MASK = "{session}"
CLASSES = ("right", "wrong", "blocked", "infra", "not_run")
CACHE = os.path.expanduser(os.environ.get("QA_RUNNER_CACHE", "~/.cache/unbrowse-qa-runner"))


def load_tasks(path=TASKS, ids=None):
    with open(path) as f:
        tasks = json.load(f)["tasks"]
    want = set(ids.split(",")) if ids else None
    return [t for t in tasks if want is None or t["id"] in want]


ROUTE_HOWS = ("called", "learned", "network")


def node_replies(lines):
    """Every reply of the node's tools in a client's stream, read whole (the gate's trace keeps 4000 characters, and a
    reply's `result.browser` sits after its data): its how, route site and path, and whether the browser answered."""
    names, out = {}, []
    for line in lines:
        try:
            ev = json.loads(line)
        except (json.JSONDecodeError, TypeError):
            continue
        for b in (ev.get("message") or {}).get("content") or []:
            if not isinstance(b, dict):
                continue
            if b.get("type") == "tool_use":
                names[b.get("id")] = b.get("name", "")
            elif b.get("type") == "tool_result" and names.get(b.get("tool_use_id"), "").startswith("mcp__unbrowse"):
                c = b.get("content")
                text = c if isinstance(c, str) else "".join(x.get("text", "") for x in (c or []) if isinstance(x, dict))
                try:
                    reply = json.loads(text)
                except (json.JSONDecodeError, TypeError):
                    reply = None
                if not isinstance(reply, dict):
                    out.append({"tool": names[b["tool_use_id"]], "json": False, "mask": MASK in (text or "")})
                    continue
                tool = names[b["tool_use_id"]]
                if reply.get("how") == "pages" and isinstance(reply.get("pages"), list):
                    # A batch answers each page as its own value; an entry carries how and ok, and browser only if
                    # the node says it.
                    for page in reply["pages"]:
                        if isinstance(page, dict):
                            out.append({"tool": tool, "json": True, "how": page.get("how"), "site": None,
                                        "path": None, "ok": page.get("ok"), "browser": page.get("browser"),
                                        "mask": MASK in json.dumps(page.get("data"))})
                    continue
                route = reply.get("route") if isinstance(reply.get("route"), dict) else {}
                result = reply.get("result") if isinstance(reply.get("result"), dict) else {}
                out.append({"tool": tool, "json": True, "how": reply.get("how"),
                            "site": route.get("site"), "path": route.get("path"),
                            "ok": result.get("ok"), "browser": result.get("browser"),
                            "mask": MASK in json.dumps(result.get("data"))})
    return out


def properties(res, lines):
    """What the runner reads for itself, beside the judge: where the answer came from and the mask rules."""
    trace = res.get("trace") or []
    unb = [c for c in trace if c["tool"].startswith("mcp__unbrowse")]
    other = sorted({c["tool"] for c in trace if not c["tool"].startswith("mcp__unbrowse") and c["tool"] not in rg.LOADS_TOOLS})
    replies = node_replies(lines)
    answered = [r for r in replies if r.get("json") and r.get("ok") is True]
    return {
        "on_node": bool(unb) and not other,
        "node_calls": len(unb),
        "other_tools": other,
        "answer_mask": MASK in json.dumps(res.get("answer") or {}),
        "reply_mask": any(r.get("mask") for r in replies),
        "by_route": any(r.get("json") and r.get("how") in ROUTE_HOWS and r.get("ok") is True for r in replies),
        "route_mask": any(MASK in str(r.get("site") or "") or MASK in str(r.get("path") or "") for r in replies),
        "browser_last": answered[-1]["browser"] if answered else None,
        "values_answered": len(answered),
        "replies": replies[-12:],
    }


def classify(res, task):
    """The task's class, and why. `res` carries the gate's outcome; the rules here only ever lower it."""
    outcome, p = res.get("outcome"), res.get("props") or {}
    if outcome is None:
        return "not_run", []
    if outcome == "infra" or not p.get("on_node"):
        return "infra", [res.get("fail_reason") or ("off_node" if not p.get("on_node") else "infra")]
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
        if (p.get("values_answered") or 0) < 2:
            lowered.append(f"browser: {p.get('values_answered') or 0} value(s) answered, so a second value without the "
                           "browser is unproven")
        elif p.get("browser_last") is True:
            lowered.append("browser: the last value still needed the browser")
        elif p.get("browser_last") is not False:
            lowered.append("browser: the last value's reply does not say whether the browser answered")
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
    return rg.cmd_prepare(_args(a))


def cmd_judges(a):
    return rg.cmd_judges(_args(a))


def cmd_collect(a):
    tasks = {t["id"]: t for t in load_tasks(a.tasks)}
    open(a.out, "a").close()
    for folder in sorted(d for d in os.listdir(a.dir) if d.startswith("round-")):
        base = os.path.join(a.dir, folder)
        for name in sorted(f for f in os.listdir(base) if f.endswith(".res.json")):
            stem = name[:-len(".res.json")]
            with open(os.path.join(base, name)) as f:
                res = json.load(f)
            if res["outcome"] is None:
                out = os.path.join(a.dir, "judge", f"{folder}-{stem}.out")
                res["outcome"] = rg.judged_outcome(res, *rg.read_verdict(rg._read_lines(out)))
            finish(res, tasks.get(res["id"], {}), rg._read_lines(os.path.join(base, stem + ".out")))
            with open(a.out, "a") as f:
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


def cmd_local(a):
    os.makedirs(a.out, exist_ok=True)
    sha = git("rev-parse", "--verify", a.ref + "^{commit}")
    bins = os.path.abspath(a.bins) if a.bins else build(sha)
    for b in ("unbrowse-node", "unb", "agent-browser"):
        if not os.access(os.path.join(bins, b), os.X_OK):
            raise SystemExit(f"no {b} in {bins}")
    a.build = f"{sha} debug ({'given: ' + bins if a.bins else 'built by the runner'})"
    a.out_results = os.path.join(a.out, "results.jsonl")
    script, whose = scratch_script(sha, a.out)
    if "has none" in whose:
        os.environ["SETTINGS_V"] = ""  # a node from before its own script read settings with no format version
    stdio = has_stdio_mcp(git("show", f"{sha}:unbrowse-node/app/src/bin/unb.rs"))
    with open(os.path.join(a.out, "run.json"), "w") as f:
        json.dump({"ref": a.ref, "sha": sha, "bins": bins, "scratch_node": whose, "runner": git("rev-parse", "HEAD"),
                   "model": a.model, "judge_model": a.judge_model, "at": time.strftime("%Y-%m-%dT%H:%M:%S%z")}, f, indent=1)
    done = rg.load_results(a.out_results)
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
    summary = {"build": build, "tasks": len(tasks), "counts": counts, "all_right": counts["right"] == len(tasks),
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
