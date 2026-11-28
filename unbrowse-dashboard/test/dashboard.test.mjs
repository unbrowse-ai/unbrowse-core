import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { filesOfArtifacts, readTree, recordFromRun, runFiles, runsSince } from "../collect/collect.mjs";
import { ARTIFACTS, WORKFLOWS, metricsFrom, parseCoverage, parseQa, parseResultsCost, parseVerdict } from "../collect/parse.mjs";
import { handleApi } from "../src/lib/api.mjs";
import { TOP1K_COUNTS, checkRecord } from "../src/lib/record.mjs";
import { spendSince } from "../src/lib/spend.mjs";
import { sign, verify } from "../src/lib/sign.mjs";
import { fakeD1 } from "./d1.mjs";

const fx = (f) => readFileSync(new URL(`fixtures/${f}`, import.meta.url), "utf8");
const KEY = "test-key";

test("a slice verdict reads as its counts", () => {
  assert.deepEqual(parseVerdict(fx("slice-verdict.md")), { right: 7, aside: 1, wrong: 1, fail: 0, error: 0, tasks: 9 });
});

test("a full verdict reads as its counts", () => {
  assert.deepEqual(parseVerdict(fx("full-verdict.md")), { right: 59, aside: 10, wrong: 0, fail: 10, error: 12, tasks: 91 });
});

test("text with no verdict line gives nothing, not zeros", () => {
  assert.equal(parseVerdict("PROMOTION_REFUSED"), null);
  assert.equal(parseResultsCost("not json\n\n"), undefined);
  assert.deepEqual(parseCoverage("{"), {});
  assert.deepEqual(parseQa("{", ""), {});
});

test("a bank run's cost is the client's and the judge's", () => {
  assert.equal(parseResultsCost(fx("slice-results.jsonl.txt")), 0.2782);
});

test("QA reads as pass, checks and cost", () => {
  assert.deepEqual(parseQa(fx("qa-verdict.json"), fx("qa-cost.json")), { qa_pass: 1, qa_checks_total: 13, qa_checks_pass: 13, cost_usd: 0.5303 });
});

test("coverage reads", () => {
  assert.deepEqual(parseCoverage(fx("coverage-summary.json")), { coverage_pct: 81.12, coverage_covered: 176870, coverage_total: 218044 });
});

// Lewis, 25 Nov 2026 (UNB-307): "remove the bank", the live-site bank shown in the dashboard. Its workflow is gone, so
// nothing collects it and no chart reads it; the top 1,000 sites, the release gate's run, are read in its place.
test("the live-site bank is not collected, and the top 1,000 sites' gate is", () => {
  assert.deepEqual(WORKFLOWS, ["CI", "Coverage", "QA", "Gate bank", "Gate 1k"]);
  assert.equal(ARTIFACTS.Bank, undefined);
  assert.deepEqual(metricsFrom("Bank", { "hard-sites-report/hard-sites.json": "{}", "bank/_temp/reads.md": "5 of 13 sites still pass" }), { metrics: {}, sites: [], spend: [] });
  const page = readFileSync(new URL("../src/routes/index.tsx", import.meta.url), "utf8");
  for (const gone of ["30 hard sites", "Live-site bank", '"Bank"', "hard_wrong", "bank_total"]) assert.ok(!page.includes(gone), gone);
  const top = metricsFrom("Gate bank", { "gate-1k-abc/verdict.md": fx("top1k-verdict.md"), "gate-1k-abc/results.jsonl": fx("slice-results.jsonl.txt") });
  assert.deepEqual(top.metrics, { top1k_right: 1210, top1k_aside: 301, top1k_wrong: 40, top1k_fail: 352, top1k_error: 0, top1k_unfinished: 12, top1k_browsed: 85, top1k_infra: 0, top1k_notrun: 0, top1k_tasks: 2000, cost_usd: 0.2782 });
  assert.ok(page.includes('has("top1k_tasks")'));
  const rec = recordFromRun({ ...run, id: 3, name: "Gate bank" }, { "gate-1k-abc/verdict.md": fx("top1k-verdict.md") });
  assert.equal(rec.metrics.top1k_right, 1210);
  assert.equal(checkRecord(rec).error, undefined, "the Worker takes the top 1,000 sites' numbers");
  // On a release branch the bench runs as Gate 1k (gate-1k.yml calls gate-bank.yml), and its numbers are read the same.
  assert.deepEqual(ARTIFACTS["Gate 1k"], [/^gate-1k-/, /^gate-bank-top1k-/]);
  const release = recordFromRun({ ...run, id: 4, name: "Gate 1k", head_branch: "release/13.2" }, { "gate-1k-abc/verdict.md": fx("top1k-verdict.md") });
  assert.equal(release.metrics.top1k_right, 1210);
  assert.equal(checkRecord(release).error, undefined);
  assert.ok(page.includes('r.workflow === "Gate 1k"'), "the panel reads Gate 1k's runs too");
});

// A full run of the top 1,000 sites writes one results.jsonl for all 2,000 tasks, answers and tool traces included,
// and that file runs past 8 MiB. Its spend is still the run's spend: reading it must not depend on its size.
test("a run's cost is read from a results file however large it is", () => {
  const dir = mkdtempSync(join(tmpdir(), "dash-test-"));
  try {
    const trace = "x".repeat(4200);
    const row = (i) => JSON.stringify({ id: `t${i}`, answer: trace, meta: { total_cost_usd: 0.01 }, judge_meta: { total_cost_usd: 0.002 } });
    const p = join(dir, "results.jsonl");
    writeFileSync(p, Array.from({ length: 2000 }, (_, i) => row(i)).join("\n") + "\n");
    assert.ok(statSync(p).size > 8 << 20, "the fixture is past 8 MiB");
    writeFileSync(join(dir, "verdict.md"), fx("top1k-verdict.md"));
    const files = readTree(dir, "gate-1k-abc");
    const { metrics } = metricsFrom("Gate 1k", files);
    assert.equal(metrics.cost_usd, 24, "2,000 tasks at $0.012 each");
    assert.equal(metrics.top1k_right, 1210);
    assert.ok(files["gate-1k-abc/results.jsonl"].length < 1 << 20, "only what the cost needs is kept in memory");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// A Gate bank run given `node_ref` benchmarks another build's node (the floor's run on the last promoted tag) with this
// commit's bench. Its verdict measured that build, not the run's branch or commit, so it is never charted as the
// branch's score; what it spent is still the run's spend. Both meta.json files are real artifacts' (runs 45860272582,
// node v13.18.1, and 45989021813, the run's own node).
test("a verdict on another build's node is never the branch's score", () => {
  const tree = "ae604f2f96c6a0e84226b1150dda5f9ca42afacc";
  const floor = recordFromRun({ ...run, id: 45860272582, name: "Gate bank" }, {
    [`gate-1k-${tree}-node-v13.18.1/verdict.md`]: fx("top1k-verdict.md"),
    [`gate-1k-${tree}-node-v13.18.1/meta.json`]: fx("top1k-node-ref-meta.json"),
    [`gate-1k-${tree}-node-v13.18.1/results.jsonl`]: fx("slice-results.jsonl.txt"),
  });
  assert.deepEqual(Object.keys(floor.metrics).filter((k) => k.startsWith("top1k_")), [], "no score from another build's node");
  assert.equal(floor.metrics.cost_usd, 0.2782, "its spend is still the run's");
  assert.equal(checkRecord(floor).error, undefined);
  // The artifact's own record is read, not only its name: a meta.json naming a node_ref is another build's run.
  const named = metricsFrom("Gate bank", { [`gate-1k-${tree}/verdict.md`]: fx("top1k-verdict.md"), [`gate-1k-${tree}/meta.json`]: fx("top1k-node-ref-meta.json") });
  assert.equal(named.metrics.top1k_right, undefined);
  // The name alone says so too, for an artifact with no meta.json.
  assert.equal(metricsFrom("Gate 1k", { [`gate-1k-${tree}-node-v13.18.1/verdict.md`]: fx("top1k-verdict.md") }).metrics.top1k_right, undefined);
  // A run on its own node still reads as its score.
  const own = metricsFrom("Gate bank", { [`gate-1k-${tree}/verdict.md`]: fx("top1k-verdict.md"), [`gate-1k-${tree}/meta.json`]: fx("top1k-meta.json") });
  assert.equal(own.metrics.top1k_right, 1210);
});

// A Gate bank run given `resume_run` starts each shard from the earlier run's results.jsonl, so its artifact carries
// the earlier run's lines and their costs beside its own. That money was spent by the earlier run, which reports it
// itself: a line written before this run was created is not this run's spend. `at` is run_gate.py's own format.
test("a resumed run's cost is only what it spent itself", () => {
  const dir = mkdtempSync(join(tmpdir(), "dash-test-"));
  try {
    const row = (id, at, c) => JSON.stringify({ id, at, answer: "x", meta: { total_cost_usd: c }, judge_meta: { total_cost_usd: c / 10 } });
    const earlier = ["top1k:a.com", "top1k:b.com", "top1k:c.com"].map((id) => row(id, "2026-11-26T17:50:16+0000", 1));
    const own = [row("top1k:c.com", "2026-11-26T18:12:08+0000", 0.5), row("top1k:d.com", "2026-11-26T18:23:13+0000", 0.5)];
    writeFileSync(join(dir, "results.jsonl"), [...earlier, ...own].join("\n") + "\n");
    writeFileSync(join(dir, "verdict.md"), fx("top1k-verdict.md"));
    const files = readTree(dir, "gate-1k-abc");
    const resumed = recordFromRun({ ...run, id: 45871252443, name: "Gate bank", created_at: "2026-11-26T17:51:40Z", run_started_at: "2026-11-26T17:51:40Z" }, files);
    assert.equal(resumed.metrics.cost_usd, 1.1, "two tasks run here at $0.55 each; the three copied lines are the earlier run's");
    assert.equal(resumed.metrics.top1k_right, 1210);
    // A re-run attempt of the same run keeps its first attempt's spend: the run is the same run from when it was created.
    const again = recordFromRun({ ...run, id: 45871252443, run_attempt: 2, name: "Gate bank", created_at: "2026-11-26T17:40:00Z", run_started_at: "2026-11-26T19:00:00Z" }, files);
    assert.equal(again.metrics.cost_usd, 4.4);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// A resume dispatched while its source run is queued or still working copies lines written after the resume was
// created, so their time cannot say they were copied. The resume step marks each line it copies with the run that
// wrote it (`copied_from_run`, run_gate.py keep); a marked line is that run's spend, never this one's.
test("a line copied from an earlier run is never this run's spend, whenever it was written", () => {
  const dir = mkdtempSync(join(tmpdir(), "dash-test-"));
  try {
    const row = (id, at, c, from) => JSON.stringify({ id, at, meta: { total_cost_usd: c }, ...(from ? { copied_from_run: from } : {}) });
    // Written by run 111 after run 222 was created (it was queued behind 111), then copied into 222.
    const copied = [row("top1k:a.com", "2026-11-26T18:00:00+0000", 1, "111"), row("top1k:b.com", "2026-11-26T18:01:00+0000", 1, "111")];
    const own = [row("top1k:c.com", "2026-11-26T18:30:00+0000", 0.5)];
    writeFileSync(join(dir, "results.jsonl"), [...copied, ...own].join("\n") + "\n");
    const files = readTree(dir, "gate-1k-abc");
    const rec = recordFromRun({ ...run, id: 222, name: "Gate bank", created_at: "2026-11-26T17:55:00Z" }, files);
    assert.equal(rec.metrics.cost_usd, 0.5, "only the line run 222 wrote");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// A top1k run's spend happens in its shards, and each shard keeps its results as gate-bank-top1k-<tree>-<i>of<n>. The
// job that joins them into gate-1k-<tree> can fail (a timeout downloading them) after every shard has paid; that spend
// is still the run's. Each line is counted once: from the shards when they are there, from the joined file when not.
test("a run whose every-shard job failed still reports what its shards spent, and each line once", () => {
  for (const wf of ["Gate bank", "Gate 1k"]) assert.ok(ARTIFACTS[wf].some((re) => re.test("gate-bank-top1k-abc-3of25")), wf);
  const shard = (c) => JSON.stringify({ id: "t", meta: { total_cost_usd: c } });
  const shardsOnly = {
    "gate-bank-top1k-abc-0of2/results.jsonl": shard(1),
    "gate-bank-top1k-abc-0of2/verdict.md": fx("top1k-verdict.md"),
    "gate-bank-top1k-abc-1of2-node-v13.18.1/results.jsonl": shard(2),
  };
  const failed = metricsFrom("Gate bank", shardsOnly);
  assert.equal(failed.metrics.cost_usd, 3, "both shards' spend");
  assert.deepEqual(Object.keys(failed.metrics), ["cost_usd"], "a shard's own verdict is not the run's score");
  const joined = metricsFrom("Gate 1k", { ...shardsOnly, "gate-1k-abc/results.jsonl": [shard(1), shard(2)].join("\n"), "gate-1k-abc/verdict.md": fx("top1k-verdict.md") });
  assert.equal(joined.metrics.cost_usd, 3, "the joined file repeats the shards' lines: counted once");
  assert.equal(joined.metrics.top1k_right, 1210);
  assert.equal(metricsFrom("Gate 1k", { "gate-1k-abc/results.jsonl": shard(4) }).metrics.cost_usd, 4, "the joined file alone still counts");
});

// A run's spend is every line it wrote, each counted once, across its attempts, its shards, the job that joins them and
// any run it resumed. A rerun keeps one artifact per attempt under one name (run 45429231057: two
// gate-bank-slice-b5b1546… artifacts, 14937039419 and 14942305099), so artifacts are told apart by id, never by name.
// Each line says which run and attempt wrote it (`written_by`, run_gate.py write_result): a line another run wrote was
// that run's spend, and the same line read from two artifacts (a shard and the joined file) is one line.
test("a run's spend counts every line it wrote once, across attempts, shards, the joined file and resumes", () => {
  const T = "0f65c171374c9aa0ec50c702478c82b754911fd8";
  const L = (id, c, by, extra = {}) => JSON.stringify({ id, at: by.at, written_by: { run: by.run, attempt: by.attempt }, meta: { total_cost_usd: c }, ...extra });
  const a1 = { run: "500", attempt: "1", at: "2026-11-28T10:10:00+0000" };
  const a2 = { run: "500", attempt: "2", at: "2026-11-28T11:10:00+0000" };
  // Run 111 wrote these after run 500 was created (500 was queued behind it); a resume of 111 copied them in.
  const r111 = { run: "111", attempt: "1", at: "2026-11-28T10:05:00+0000" };
  const copied = [L("top1k:x.com", 8, r111, { copied_from_run: "111" }), L("top1k:y.com", 16, r111)];
  const art = (id, name, at, lines, extra = {}) => ({ id, name, created_at: at, files: { "results.jsonl": lines.join("\n") + "\n", ...extra } });
  const S0 = `gate-bank-top1k-${T}-0of2`, S1 = `gate-bank-top1k-${T}-1of2`, J = `gate-1k-${T}`;
  const s0first = art(1, S0, "2026-11-28T10:20:00Z", [L("top1k:a.com", 1, a1)]);
  const s0again = art(2, S0, "2026-11-28T11:20:00Z", [L("top1k:a.com", 2, a2)]);
  const s1 = art(3, S1, "2026-11-28T10:21:00Z", [L("top1k:b.com", 4, a1)]);
  const joined = (id, at, verdict) => art(id, J, at, [L("top1k:a.com", 2, a2), L("top1k:b.com", 4, a1)], { "verdict.md": verdict });
  const v1300 = fx("top1k-verdict.md").replace("right 1210", "right 1300");
  const resumedFirst = art(6, S0, "2026-11-28T10:20:00Z", [...copied, L("top1k:a.com", 1, a1)]);
  const resumedAgain = art(7, S0, "2026-11-28T11:20:00Z", [...copied, L("top1k:a.com", 2, a2)]);
  // Lines from before written_by: the joined file repeats the shard's line, which is still one line.
  const legacy = JSON.stringify({ id: "top1k:c.com", at: "2026-11-28T10:30:00+0000", meta: { total_cost_usd: 32 } });
  const cases = {
    "one attempt, joined": { list: [s0first, s1, art(4, J, "2026-11-28T10:30:00Z", [L("top1k:a.com", 1, a1), L("top1k:b.com", 4, a1)], { "verdict.md": fx("top1k-verdict.md") })], cost: 5, right: 1210 },
    "a shard rerun, joined": { list: [s0first, s0again, s1, joined(4, "2026-11-28T11:30:00Z", fx("top1k-verdict.md"))], cost: 7, right: 1210 },
    "a shard rerun, the joining job failed": { list: [s0first, s0again, s1], cost: 7 },
    "the joining job rerun too": { list: [s0first, s0again, s1, joined(4, "2026-11-28T11:30:00Z", fx("top1k-verdict.md")), joined(5, "2026-11-28T12:30:00Z", v1300)], cost: 7, right: 1300 },
    "a resume, joined": { list: [resumedFirst, s1, art(4, J, "2026-11-28T10:30:00Z", [...copied, L("top1k:a.com", 1, a1), L("top1k:b.com", 4, a1)], { "verdict.md": fx("top1k-verdict.md") })], cost: 5, right: 1210 },
    "a resume, a shard rerun, the joining job failed": { list: [resumedFirst, resumedAgain, s1], cost: 7 },
    "lines from before written_by, joined": { list: [art(8, S0, "2026-11-28T10:20:00Z", [legacy]), art(9, J, "2026-11-28T10:30:00Z", [legacy])], cost: 32 },
  };
  const got = {};
  const want = {};
  for (const [name, c] of Object.entries(cases)) {
    // Listed newest first, as the API lists them: the order read must not depend on it.
    const files = filesOfArtifacts([...c.list].reverse(), ARTIFACTS["Gate bank"], (a, dir) => {
      mkdirSync(dir, { recursive: true });
      for (const [f, text] of Object.entries(a.files)) writeFileSync(join(dir, f), text);
    });
    const rec = recordFromRun({ ...run, id: 500, name: "Gate bank", created_at: "2026-11-28T10:00:00Z" }, files);
    got[name] = { cost: rec.metrics.cost_usd, right: rec.metrics.top1k_right };
    want[name] = { cost: c.cost, right: c.right };
  }
  assert.deepEqual(got, want);
});

// A stand-in GitHub API: each list served 100 a page, as GitHub serves it, from { "<path without query>": [items] }.
function fakeGitHub(lists, single = {}) {
  const asked = [];
  const get = (path) => {
    asked.push(path);
    const u = new URL(`https://api/${path}`);
    if (single[u.pathname.slice(1)]) return single[u.pathname.slice(1)];
    const key = Object.keys(lists).find((k) => u.pathname.slice(1) === k.split("#")[0] && (!k.includes("#") || u.search.includes(k.split("#")[1])));
    // Another run's artifacts of a name, when a test gives none: no other run keeps one.
    if (!key && u.pathname.endsWith("/actions/artifacts") && u.searchParams.get("name")) return { total_count: 0, artifacts: [] };
    if (!key) throw new Error(`unexpected api call: ${path}`);
    const per = Number(u.searchParams.get("per_page") || 30);
    const page = Number(u.searchParams.get("page") || 1);
    const items = lists[key];
    const field = u.pathname.endsWith("/jobs") ? "jobs" : u.pathname.endsWith("/artifacts") ? "artifacts" : "workflow_runs";
    return { total_count: items.length, [field]: items.slice((page - 1) * per, page * per) };
  };
  return { get, asked };
}
const R = "repos/unbrowse-ai/unbrowse-core/actions";
const writeArtifact = (a, dir) => {
  mkdirSync(dir, { recursive: true });
  for (const [f, text] of Object.entries(a.files ?? {})) writeFileSync(join(dir, f), text);
};

// GitHub serves a list 100 at a time. A run of 64 shards rerun in full keeps 128 shard artifacts, and a list read only
// to its first page leaves the rest's spend out. Every list the collector reads (a run's artifacts, an attempt's jobs,
// a branch's runs) is read to its last page, through one helper.
test("every GitHub list the collector reads is read to its last page", () => {
  const T = "0f65c171374c9aa0ec50c702478c82b754911fd8";
  const artifacts = Array.from({ length: 130 }, (_, i) => ({
    id: 1000 + i, name: `gate-bank-top1k-${T}-${i}of130`, created_at: "2026-11-28T10:20:00Z",
    files: { "results.jsonl": JSON.stringify({ id: `top1k:s${i}.com`, meta: { total_cost_usd: 1 } }) + "\n" },
  }));
  const gh = fakeGitHub({ [`${R}/runs/700/artifacts`]: artifacts });
  const run700 = { ...run, id: 700, run_attempt: 1, name: "Gate bank", created_at: "2026-11-28T10:00:00Z" };
  const { files, earlier } = runFiles(run700, { get: gh.get, unpack: writeArtifact });
  assert.equal(recordFromRun(run700, files, { earlier }).metrics.cost_usd, 130, "all 130 shards' spend");
  const runs = Array.from({ length: 230 }, (_, i) => ({ id: i + 1, name: "Gate bank", event: "push", status: "completed" }));
  assert.equal(runsSince("staging", "2026-11-01", fakeGitHub({ [`${R}/runs#branch=staging`]: runs }).get).length, 230);
});

// A run's score and its conclusion come from the same attempt: the newest. An artifact carries no attempt, but the
// upload step that made it does: each attempt's jobs (a job carried over from an earlier attempt keeps its steps' times)
// and their upload steps say which attempt's artifact it is. When the newest attempt left no verdict, the run shows no
// score beside its conclusion, never an older attempt's; spend is still every attempt's.
test("a run's score is its newest attempt's or none, in either order", () => {
  const T = "0f65c171374c9aa0ec50c702478c82b754911fd8";
  const up = (from, to) => ({ name: "Run actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9", started_at: from, completed_at: to });
  const job = (name, attempt, from, to, steps = [], conclusion = "success") => ({ name, run_attempt: attempt, started_at: from, completed_at: to, conclusion, steps });
  const filler = (n) => Array.from({ length: 120 }, (_, i) => job(`filler ${i}`, n, "2026-11-28T09:00:00Z", "2026-11-28T09:00:01Z"));
  const shardJob = (n) => job("Gate bank (top1k, shard 0)", n, "2026-11-28T10:01:00Z", "2026-11-28T10:30:00Z", [up("2026-11-28T10:29:00Z", "2026-11-28T10:29:05Z")]);
  const shard = { id: 1, name: `gate-bank-top1k-${T}-0of1`, created_at: "2026-11-28T10:29:03Z", files: { "results.jsonl": JSON.stringify({ id: "top1k:a.com", meta: { total_cost_usd: 2 } }) + "\n" } };
  const verdict = (id, at, right) => ({ id, name: `gate-1k-${T}`, created_at: at, files: { "verdict.md": fx("top1k-verdict.md").replace("right 1210", `right ${right}`) } });
  const joinOk1 = job("Gate bank (top1k, every shard)", 1, "2026-11-28T10:31:00Z", "2026-11-28T10:40:00Z", [up("2026-11-28T10:39:00Z", "2026-11-28T10:39:05Z")]);
  const joinFailed = (n, from, to) => job("Gate bank (top1k, every shard)", n, from, to, [{ name: "Every shard's score", started_at: from, completed_at: to }], "failure");
  const joinOk2 = job("Gate bank (top1k, every shard)", 2, "2026-11-28T12:01:00Z", "2026-11-28T12:10:00Z", [up("2026-11-28T12:09:00Z", "2026-11-28T12:09:05Z")]);
  const carried = (j) => ({ ...j, run_attempt: 2 });
  const cases = {
    "the first attempt scored, the rerun failed before its verdict": {
      conclusion: "failure", jobs: { 1: [shardJob(1), joinOk1], 2: [...filler(2), carried(shardJob(1)), joinFailed(2, "2026-11-28T12:01:00Z", "2026-11-28T12:05:00Z")] },
      artifacts: [shard, verdict(2, "2026-11-28T10:39:02Z", 1210)], want: { conclusion: "failure", right: undefined, cost: 2 } },
    "the first attempt failed before its verdict, the rerun scored": {
      conclusion: "success", jobs: { 1: [shardJob(1), joinFailed(1, "2026-11-28T10:31:00Z", "2026-11-28T10:35:00Z")], 2: [...filler(2), carried(shardJob(1)), joinOk2] },
      artifacts: [shard, verdict(3, "2026-11-28T12:09:02Z", 1300)], want: { conclusion: "success", right: 1300, cost: 2 } },
    "both attempts scored": {
      conclusion: "success", jobs: { 1: [shardJob(1), joinOk1], 2: [...filler(2), carried(shardJob(1)), joinOk2] },
      artifacts: [shard, verdict(2, "2026-11-28T10:39:02Z", 1210), verdict(3, "2026-11-28T12:09:02Z", 1300)], want: { conclusion: "success", right: 1300, cost: 2 } },
    "the rerun carried the verdict's job over": {
      conclusion: "success", jobs: { 1: [shardJob(1), joinOk1, job("Dashboard", 1, "2026-11-28T10:41:00Z", "2026-11-28T10:42:00Z", [], "failure")], 2: [...filler(2), carried(shardJob(1)), carried(joinOk1), job("Dashboard", 2, "2026-11-28T12:01:00Z", "2026-11-28T12:02:00Z")] },
      artifacts: [shard, verdict(2, "2026-11-28T10:39:02Z", 1210)], want: { conclusion: "success", right: 1210, cost: 2 } },
  };
  const got = {};
  const want = {};
  for (const [name, c] of Object.entries(cases)) {
    const r = { ...run, id: 600, run_attempt: 2, name: "Gate bank", conclusion: c.conclusion, created_at: "2026-11-28T10:00:00Z", run_started_at: "2026-11-28T12:00:00Z", updated_at: "2026-11-28T12:11:00Z" };
    const gh = fakeGitHub({ [`${R}/runs/600/artifacts`]: [...c.artifacts].reverse(), [`${R}/runs/600/attempts/1/jobs`]: c.jobs[1], [`${R}/runs/600/attempts/2/jobs`]: c.jobs[2] });
    const { files, earlier } = runFiles(r, { get: gh.get, unpack: writeArtifact });
    const rec = recordFromRun(r, files, { earlier });
    got[name] = { conclusion: rec.conclusion, right: rec.metrics.top1k_right, cost: rec.metrics.cost_usd };
    want[name] = c.want;
  }
  assert.deepEqual(got, want);
});

// A resume made before result lines named their writer copied the earlier run's lines unchanged, and one dispatched
// while that run was still working copied lines written after the resume was created: neither mark nor time tells them
// apart. Such a line is still in the earlier run's own artifact of the same name, so a line an earlier run already
// holds (the same task, written at the same moment, at the same cost) is that run's spend, never counted again.
test("a resume from before written_by never counts a line an earlier run holds", () => {
  const T = "0f65c171374c9aa0ec50c702478c82b754911fd8";
  const N = `gate-bank-top1k-${T}-0of1`;
  const line = (id, at, c) => JSON.stringify({ id, at, meta: { total_cost_usd: c } });
  const a90 = { id: 90, name: N, created_at: "2026-11-26T18:20:00Z", workflow_run: { id: 790 }, files: { "results.jsonl": line("top1k:x.com", "2026-11-26T18:00:00+0000", 1) + "\n" } };
  // Run 800 was created at 17:55, queued behind 790, and resumed it: its first line is 790's, copied unchanged.
  const a80 = { id: 80, name: N, created_at: "2026-11-26T18:40:00Z", workflow_run: { id: 800 }, files: { "results.jsonl": [line("top1k:x.com", "2026-11-26T18:00:00+0000", 1), line("top1k:y.com", "2026-11-26T18:30:00+0000", 0.5)].join("\n") + "\n" } };
  const named = { [`${R}/artifacts#name=${encodeURIComponent(N)}`]: [a80, a90] };
  const cost = (id, created, own) => {
    const r = { ...run, id, run_attempt: 1, name: "Gate bank", created_at: created };
    const gh = fakeGitHub({ [`${R}/runs/${id}/artifacts`]: [own], ...named });
    const { files, earlier, claimed } = runFiles(r, { get: gh.get, unpack: writeArtifact });
    return recordFromRun(r, files, { earlier, claimed }).metrics.cost_usd;
  };
  assert.equal(cost(800, "2026-11-26T17:55:00Z", a80), 0.5, "the resume's own line only");
  assert.equal(cost(790, "2026-11-26T17:50:00Z", a90), 1, "the line stays the run's that wrote it");
  // Lines that name their writer need no such look: no other run's artifacts are asked for.
  const stamped = { id: 81, name: N, created_at: "2026-11-28T10:40:00Z", workflow_run: { id: 801 }, files: { "results.jsonl": JSON.stringify({ id: "top1k:z.com", at: "2026-11-28T10:30:00+0000", written_by: { run: "801", attempt: "1" }, meta: { total_cost_usd: 2 } }) + "\n" } };
  const gh = fakeGitHub({ [`${R}/runs/801/artifacts`]: [stamped] });
  const r801 = { ...run, id: 801, run_attempt: 1, name: "Gate bank", created_at: "2026-11-28T10:00:00Z" };
  const got = runFiles(r801, { get: gh.get, unpack: writeArtifact });
  assert.equal(recordFromRun(r801, got.files, got).metrics.cost_usd, 2);
  assert.ok(!gh.asked.some((p) => p.includes("/actions/artifacts?")), gh.asked.join("\n"));
});

// Spend is counted on the day it was spent: each result line says when it was written (`at`), so a run rerun today
// after spending ten days ago adds only today's spend to the last seven days. A record carries its spend by UTC day;
// a line that says no time, and a run stored before the record carried it, count on the day the run finished.
test("spend counts on the day each line was written, not the day the run was collected", async () => {
  const L = (id, at, c) => JSON.stringify({ id, at, written_by: { run: "900", attempt: at < "2026-11-20" ? "1" : "2" }, meta: { total_cost_usd: c } });
  const files = { [`gate-bank-top1k-abc-0of1/1/results.jsonl`]: [L("top1k:a.com", "2026-11-18T09:00:00+0000", 120), L("top1k:b.com", "2026-11-18T23:59:00+0000", 80)].join("\n"),
                  [`gate-bank-top1k-abc-0of1/2/results.jsonl`]: [L("top1k:a.com", "2026-11-28T08:00:00+0000", 50), JSON.stringify({ id: "top1k:c.com", meta: { total_cost_usd: 1 } })].join("\n") };
  const r = { ...run, id: 900, run_attempt: 2, name: "Gate bank", created_at: "2026-11-18T08:00:00Z", run_started_at: "2026-11-28T07:00:00Z", updated_at: "2026-11-28T09:00:00Z" };
  const rec = recordFromRun(r, files);
  assert.equal(rec.metrics.cost_usd, 251);
  assert.deepEqual(rec.spend, [{ day: "2026-11-18", usd: 200 }, { day: "2026-11-28", usd: 51 }]);
  const { record, error } = checkRecord(rec);
  assert.equal(error, undefined);
  assert.deepEqual(record.spend, rec.spend);
  assert.equal(checkRecord({ ...rec, spend: [{ day: "18 Nov", usd: 1 }] }).error, "spend");
  assert.equal(checkRecord({ ...rec, spend: [{ day: "2026-11-18", usd: -1 }] }).error, "spend");
  const env = { DB: fakeD1(), INGEST_KEY: KEY };
  assert.equal((await post(env, rec)).status, 200);
  const old = { ...recordFromRun({ ...run, id: 901, name: "QA", updated_at: "2026-11-27T10:00:00Z" }, { "qa-report/qa-verdict.json": fx("qa-verdict.json"), "qa-report/qa-cost.json": JSON.stringify({ total_cost_usd: 10 }) }) };
  delete old.spend; // stored before records carried their spend
  assert.equal((await post(env, old)).status, 200);
  const gone = { ...recordFromRun({ ...run, id: 902, name: "QA", updated_at: "2026-11-10T10:00:00Z" }, { "qa-report/qa-verdict.json": fx("qa-verdict.json"), "qa-report/qa-cost.json": JSON.stringify({ total_cost_usd: 99 }) }) };
  assert.equal((await post(env, gone)).status, 200);
  const { runs } = await (await get(env, "/api/runs?branch=staging&days=365")).json();
  assert.deepEqual(runs.find((x) => x.run_id === 900).spend, rec.spend, "kept as sent");
  assert.equal(spendSince(runs, Date.parse("2026-11-28T12:00:00Z")), 61, "today's 51 and the older record's 10, not the 200 of ten days ago");
  const page = readFileSync(new URL("../src/routes/index.tsx", import.meta.url), "utf8");
  assert.ok(page.includes("spendSince(costed"), "the page's seven-day total is spendSince's");
});

// The top 1,000 sites' verdict counts every task under one category, and its chart stacks every one: a bar is as tall
// as the run's tasks, so a task unfinished, answered warm through the browser, lost to infrastructure or not run shows
// instead of disappearing.
test("the top 1,000 sites' categories add up to its tasks, and the chart stacks each", () => {
  const v = parseVerdict(fx("top1k-verdict.md"), TOP1K_COUNTS);
  assert.equal(TOP1K_COUNTS.reduce((s, c) => s + (v[c.key] ?? 0), 0), v.tasks);
  // The categories are promotion_gate.py's, in its order, then the tasks with no result.
  const gate = readFileSync(new URL("../../.github/scripts/promotion_gate.py", import.meta.url), "utf8");
  const counted = gate.match(/^COUNTED_IN_ORDER = \(([^)]*)\)/m)[1].match(/"([a-z_]+)"/g).map((w) => w.slice(1, -1).replaceAll("_", " "));
  assert.deepEqual(TOP1K_COUNTS.map((c) => c.label), [...counted, "not run"]);
  const rec = recordFromRun({ ...run, id: 5, name: "Gate 1k" }, { "gate-1k-abc/verdict.md": fx("top1k-verdict.md") });
  assert.equal(checkRecord(rec).error, undefined);
  assert.equal(rec.metrics.top1k_unfinished, 12);
  assert.equal(rec.metrics.top1k_browsed, 85);
  const page = readFileSync(new URL("../src/routes/index.tsx", import.meta.url), "utf8");
  assert.ok(page.includes("TOP1K_COUNTS.map") && page.includes("series={top1kSeries}"), "the top 1,000 chart stacks every category");
});

test("a workflow's artifacts become metrics under the right scope", () => {
  const gb = metricsFrom("Gate bank", {
    "gate-bank-full-abc/verdict.md": fx("full-verdict.md"),
    "gate-bank-full-abc/results.jsonl": fx("slice-results.jsonl.txt"),
  });
  assert.equal(gb.metrics.full_right, 59);
  assert.equal(gb.metrics.slice_right, undefined);
  assert.equal(gb.metrics.cost_usd, 0.2782);
  assert.deepEqual(metricsFrom("CI", { "x/verdict.md": fx("slice-verdict.md") }), { metrics: {}, sites: [], spend: [] });
});

const run = {
  id: 44729682568,
  run_attempt: 1,
  name: "QA",
  head_branch: "staging",
  head_sha: "337ba4b8d1539d4a89691f83ffcfa1dd7cb66c0e",
  event: "push",
  conclusion: "success",
  run_started_at: "2026-11-20T11:41:44Z",
  updated_at: "2026-11-20T11:52:35Z",
};

test("a run becomes a record the Worker accepts, with its wall-clock", () => {
  const { record, error } = checkRecord(recordFromRun(run, { "qa-report/qa-verdict.json": fx("qa-verdict.json") }));
  assert.equal(error, undefined);
  assert.equal(record.wall_s, 651);
  assert.equal(record.metrics.qa_checks_pass, 13);
});

test("a record with junk is refused", () => {
  const ok = recordFromRun(run, {});
  assert.equal(checkRecord({ ...ok, sha: "not a sha" }).error, "sha");
  assert.equal(checkRecord({ ...ok, metrics: { made_up: 1 } }).error, "metric made_up");
  assert.equal(checkRecord({ ...ok, metrics: { cost_usd: "1" } }).error, "metric cost_usd");
  assert.equal(checkRecord({ ...ok, conclusion: "great" }).error, "conclusion");
  assert.equal(checkRecord({ ...ok, sites: [{ site: "x.com", label: "fine" }] }).error, "site label");
});

test("a signature checks out only with the key, the body and a fresh time", async () => {
  const now = 1_800_000_000;
  const s = await sign(KEY, "{}", now);
  assert.equal(await verify(KEY, "{}", s.time, s.signature, now), null);
  assert.equal(await verify("other", "{}", s.time, s.signature, now), "bad signature");
  assert.equal(await verify(KEY, "{ }", s.time, s.signature, now), "bad signature");
  assert.equal(await verify(KEY, "{}", s.time, s.signature, now + 601), "stale");
  assert.equal(await verify(KEY, "{}", null, null, now), "unsigned");
  assert.equal(await verify("", "{}", s.time, s.signature, now), "no key configured");
});

async function post(env, body, key = KEY) {
  const text = JSON.stringify(body);
  const { time, signature } = await sign(key, text);
  return handleApi(new Request("https://d/api/ingest", { method: "POST", body: text, headers: { "x-dashboard-time": time, "x-dashboard-signature": signature } }), env);
}
const get = (env, path) => handleApi(new Request(`https://d${path}`), env);

test("the ingest door keeps a signed run, refuses the rest, and the read door shows it", async () => {
  const env = { DB: fakeD1(), INGEST_KEY: KEY };
  const rec = recordFromRun(run, { "qa-report/qa-verdict.json": fx("qa-verdict.json"), "qa-report/qa-cost.json": fx("qa-cost.json") });
  assert.equal((await post(env, rec, "wrong-key")).status, 401);
  assert.equal((await handleApi(new Request("https://d/api/ingest", { method: "POST", body: "{}" }), env)).status, 401);
  assert.equal((await post(env, { ...rec, sha: "zz" })).status, 400);
  assert.equal((await get(env, "/api/runs")).status, 200);
  assert.deepEqual(await (await get(env, "/api/runs")).json(), { runs: [] });
  assert.equal((await post(env, rec)).status, 200);
  assert.equal((await post(env, rec)).status, 200); // a repeat is the same row
  const { runs } = await (await get(env, "/api/runs?branch=staging&days=365")).json();
  assert.equal(runs.length, 1);
  assert.equal(runs[0].metrics.cost_usd, 0.5303);
  assert.deepEqual((await (await get(env, "/api/runs?branch=main&days=365")).json()).runs, []);
  assert.equal((await (await get(env, "/healthz")).json()).runs, 1);
});

test("an older attempt never overwrites a newer one, and a run's sites are kept per run", async () => {
  const env = { DB: fakeD1(), INGEST_KEY: KEY };
  const rec = { ...recordFromRun({ ...run, id: 7, run_attempt: 2 }, {}), sites: [
    { site: "etsy.com", label: "walled", seconds: 30 }, { site: "g2.com", label: "wrong", seconds: 164 }, { site: "ebay.com", label: "right", seconds: 12 },
  ] };
  assert.equal((await post(env, rec)).status, 200);
  assert.equal((await post(env, { ...rec, attempt: 1, conclusion: "failure", sites: [] })).status, 200);
  const [row] = (await (await get(env, "/api/runs?days=365")).json()).runs;
  assert.equal(row.conclusion, "success");
  const { sites } = await (await get(env, "/api/sites?run=7")).json();
  assert.equal(sites.length, 3);
  assert.equal((await get(env, "/api/sites?run=x")).status, 400);
  assert.equal(await get(env, "/nope"), null);
});

test("the deploy gate's made-up runs show only when asked for by branch, and go a day later", async () => {
  const env = { DB: fakeD1(), INGEST_KEY: KEY };
  const gate = { ...recordFromRun({ ...run, id: 9, head_branch: "gate-x" }, {}) };
  assert.equal((await post(env, gate)).status, 200);
  assert.equal((await post(env, recordFromRun(run, {}))).status, 200);
  assert.deepEqual((await (await get(env, "/api/runs?branch=all&days=365")).json()).runs.map((r) => r.run_id), [run.id]);
  assert.equal((await (await get(env, "/api/runs?branch=gate-x&days=365")).json()).runs.length, 1);
  assert.equal((await (await get(env, "/api/runs?branch=no%20spaces&days=365")).json()).runs[0].branch, "staging");
  const { saveRun } = await import("../src/lib/db.mjs");
  const { record } = checkRecord({ ...gate, run_id: 10, branch: "gate-y" });
  await saveRun(env.DB, record, new Date(Date.now() + 2 * 86400_000).toISOString());
  assert.equal((await (await get(env, "/api/runs?branch=gate-x&days=365")).json()).runs.length, 0);
});
