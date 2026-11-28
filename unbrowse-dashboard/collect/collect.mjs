#!/usr/bin/env node
// Collect CI runs' numbers and post them, signed, to the dashboard.
//
//   node collect.mjs run <run-id> [--conclusion <c>] [--in-progress] [--soft] [--post <url>] [--dry]
//   node collect.mjs backfill --since <date> [--branches staging,main] [--also <id,id>] [--post <url>] [--dry]
//
// Needs `gh` signed in (GH_TOKEN in CI) and DASHBOARD_INGEST_KEY to post. --in-progress is for a workflow's own last
// job: the run has not ended, so the end is now and the conclusion is given. --soft never fails the caller (a
// workflow's job must not go red because the dashboard is down): it prints a warning instead.
// Markers: DASHBOARD_POST_OK run=… metrics=… sites=…   DASHBOARD_BACKFILL_OK runs=… posted=… metrics=… failed=0

import { execFileSync } from "node:child_process";
import { closeSync, mkdtempSync, openSync, readFileSync, readSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { checkRecord } from "../src/lib/record.mjs";
import { sign } from "../src/lib/sign.mjs";
import { ARTIFACTS, WORKFLOWS, hasUnstampedCost, lineKeys, metricsFrom, resultCostLine } from "./parse.mjs";

const REPO = process.env.GITHUB_REPOSITORY || "unbrowse-ai/unbrowse-core";
const TRUSTED_EVENTS = new Set(["push", "schedule", "workflow_dispatch"]);

function args(argv) {
  const out = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith("--")) out._.push(a);
    else if (["--in-progress", "--soft", "--dry"].includes(a)) out[a.slice(2)] = true;
    else out[a.slice(2)] = argv[++i];
  }
  return out;
}

const gh = (...a) => execFileSync("gh", a, { encoding: "utf8", maxBuffer: 64 << 20, stdio: ["ignore", "pipe", "pipe"] });
const ghJson = (path) => JSON.parse(gh("api", path));

// Each line of a file, read a piece at a time so a file of any size never sits in memory whole.
function eachLine(path, fn) {
  const fd = openSync(path, "r");
  try {
    const buf = Buffer.alloc(1 << 20);
    let rest = Buffer.alloc(0);
    for (let n; (n = readSync(fd, buf, 0, buf.length, null)) > 0; ) {
      const chunk = rest.length ? Buffer.concat([rest, buf.subarray(0, n)]) : buf.subarray(0, n);
      let start = 0;
      for (let i; (i = chunk.indexOf(10, start)) !== -1; start = i + 1) fn(chunk.toString("utf8", start, i));
      rest = Buffer.from(chunk.subarray(start));
    }
    if (rest.length) fn(rest.toString("utf8"));
  } finally {
    closeSync(fd);
  }
}

// An artifact's files that hold numbers, as text. A results.jsonl is kept as its cost lines alone, whatever its size
// (a full run of the top 1,000 sites writes one past 8 MiB); anything else past 8 MiB is left out.
export function readTree(dir, prefix) {
  const files = {};
  const walk = (d) => {
    for (const name of readdirSync(d)) {
      const p = join(d, name);
      const st = statSync(p);
      const key = `${prefix}/${relative(dir, p)}`;
      if (st.isDirectory()) walk(p);
      else if (name === "results.jsonl") {
        const kept = [];
        eachLine(p, (line) => {
          const slim = resultCostLine(line);
          if (slim) kept.push(slim);
        });
        files[key] = kept.join("\n");
      } else if (/\.(md|json|jsonl)$/.test(name) && st.size < 8 << 20) files[key] = readFileSync(p, "utf8");
    }
  };
  walk(dir);
  return files;
}

// The wanted artifacts of a list, oldest first, each unpacked by `unpack(artifact, dir)` and read into memory under
// "<name>/<id>/". A rerun keeps one artifact per attempt under one name (run 45429231057), so artifacts are told apart by
// id, never by name: every attempt's files are read, and where one is read for a score the newest is last. Expired ones
// are skipped.
export function filesOfArtifacts(list, wanted, unpack) {
  const tmp = mkdtempSync(join(tmpdir(), "dash-"));
  try {
    const files = {};
    const read = list
      .filter((a) => !a.expired && wanted.some((re) => re.test(a.name)))
      .sort((x, y) => (x.created_at || "").localeCompare(y.created_at || "") || x.id - y.id);
    for (const a of read) {
      const dir = join(tmp, String(a.id));
      unpack(a, dir);
      Object.assign(files, readTree(dir, `${a.name}/${a.id}`));
    }
    return files;
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
}

// One artifact, fetched by its id (a name can stand for several), unpacked into dir. Python's zipfile keeps every entry
// inside dir.
function unpackById(a, dir) {
  const zip = `${dir}.zip`;
  writeFileSync(zip, execFileSync("gh", ["api", `repos/${REPO}/actions/artifacts/${a.id}/zip`], { maxBuffer: 1 << 30, stdio: ["ignore", "pipe", "pipe"] }));
  execFileSync("python3", ["-I", "-m", "zipfile", "-e", zip, dir], { stdio: ["ignore", "pipe", "pipe"] });
}

// Every item of a GitHub list, read to its last page (GitHub serves 100 at most a page). `field` is the list's key in
// each page ("artifacts", "jobs", "workflow_runs"). Every list the collector reads goes through here.
export function listAll(path, field, get = ghJson) {
  const items = [];
  for (let page = 1; ; page++) {
    const doc = get(`${path}${path.includes("?") ? "&" : "?"}per_page=100&page=${page}`);
    const got = doc?.[field] ?? [];
    items.push(...got);
    if (got.length < 100 || (Number.isFinite(doc?.total_count) && items.length >= doc.total_count)) return items;
  }
}

// When a step that uploads an artifact ran: GitHub names a step that only `uses:` an action "Run <action>@<ref>".
const uploads = (jobs) =>
  jobs.flatMap((j) => (j.steps ?? []).filter((s) => /upload-artifact/i.test(s.name ?? "") && s.started_at).map((s) => ({
    key: `${j.name}|${s.started_at}|${s.completed_at}`,
    from: Date.parse(s.started_at),
    to: s.completed_at ? Date.parse(s.completed_at) : Infinity,
  })));

// The ids of a run's artifacts that an earlier attempt made, not its newest one (`jobs[n]`: attempt n's jobs). An
// artifact says nothing of its attempt; the upload step that made it does. The newest attempt's jobs include those it
// carried over from an earlier attempt, with their steps' times, so an artifact made inside one of the newest attempt's
// upload steps, and inside no upload step of an execution the newest attempt ran again, is the newest attempt's. One
// made in no upload step either list shows is the newest attempt's when it was made after that attempt began.
export function earlierArtifacts(run, artifacts, jobs) {
  const n = run.run_attempt ?? 1;
  const earlier = new Set();
  if (n <= 1) return earlier;
  const newest = uploads(jobs[n] ?? []);
  const kept = new Set(newest.map((w) => w.key));
  const redone = Object.entries(jobs).filter(([k]) => Number(k) < n).flatMap(([, js]) => uploads(js)).filter((w) => !kept.has(w.key));
  const began = Date.parse(run.run_started_at);
  for (const a of artifacts) {
    const at = Date.parse(a.created_at);
    const inside = (ws) => ws.some((w) => w.from <= at && at <= w.to);
    const mine = inside(newest);
    const theirs = inside(redone);
    if (mine && !theirs) continue;
    if (!mine && !theirs && !(at < began)) continue;
    earlier.add(a.id);
  }
  return earlier;
}

// The lines earlier runs hold: the identity keys (parse.mjs lineKeys) of the results lines in every artifact an earlier
// run keeps under the name of one of this run's top1k shards. A resume starts a shard from the same shard of an earlier
// run, so a line it copied is in that run's artifact of the same name. Read only when this run holds a costed line that
// says neither who wrote it nor that it was copied (from before run_gate.py said so); otherwise nothing is asked.
export function claimedLines(run, list, files, { get = ghJson, unpack = unpackById } = {}) {
  const claimed = new Set();
  const results = Object.keys(files).filter((p) => p.startsWith("gate-bank-top1k-") && p.endsWith("/results.jsonl"));
  const names = new Set(results.filter((p) => hasUnstampedCost(files[p])).map((p) => p.slice(0, p.indexOf("/"))));
  for (const name of names) {
    const theirs = listAll(`repos/${REPO}/actions/artifacts?name=${encodeURIComponent(name)}`, "artifacts", get).filter(
      (a) => !a.expired && a.name === name && Number(a.workflow_run?.id) < Number(run.id),
    );
    if (!theirs.length) continue;
    const got = filesOfArtifacts(theirs, [/^gate-bank-top1k-/], unpack);
    for (const [p, text] of Object.entries(got)) if (p.endsWith("/results.jsonl")) for (const k of lineKeys(text)) claimed.add(k);
  }
  return claimed;
}

// The artifacts of a run that hold numbers, read into memory: { files, earlier, claimed } (earlier: the ids an earlier
// attempt made, see earlierArtifacts; claimed: the lines earlier runs hold, see claimedLines). `get` reads one GitHub API
// path, `unpack` one artifact into a folder.
export function runFiles(run, { get = ghJson, unpack = unpackById } = {}) {
  const wanted = ARTIFACTS[run.name];
  if (!wanted) return { files: {}, earlier: new Set(), claimed: new Set() };
  const list = listAll(`repos/${REPO}/actions/runs/${run.id}/artifacts`, "artifacts", get);
  const jobs = {};
  for (let k = 1; k <= (run.run_attempt ?? 1) && run.run_attempt > 1; k++) {
    jobs[k] = listAll(`repos/${REPO}/actions/runs/${run.id}/attempts/${k}/jobs`, "jobs", get);
  }
  const files = filesOfArtifacts(list, wanted, unpack);
  return { files, earlier: earlierArtifacts(run, list, jobs), claimed: claimedLines(run, list, files, { get, unpack }) };
}

// The ids of the runs to backfill on a branch since a date.
export function runsSince(branch, since, get = ghJson) {
  return listAll(`repos/${REPO}/actions/runs?branch=${encodeURIComponent(branch)}&created=%3E%3D${since}`, "workflow_runs", get)
    .filter((r) => WORKFLOWS.includes(r.name) && TRUSTED_EVENTS.has(r.event) && r.status === "completed")
    .map((r) => r.id);
}

export function recordFromRun(run, files, opts = {}) {
  // created_at, not run_started_at: a re-run attempt is the same run, and what its first attempt spent is still its own.
  // A score is read only from the newest attempt's artifacts (opts.earlier: the ids an earlier attempt made), so it is
  // always the attempt whose conclusion it stands beside; what every attempt spent is still the run's.
  const earlier = opts.earlier ?? new Set();
  const scored = (p) => !earlier.has(Number(p.split("/")[1]));
  // Spend that says no time of its own is counted on the day the run ended.
  const finished = opts.inProgress ? new Date().toISOString() : run.updated_at;
  const day = typeof finished === "string" && !Number.isNaN(Date.parse(finished)) ? new Date(finished).toISOString().slice(0, 10) : undefined;
  const { metrics, sites, spend } = metricsFrom(run.name, files, { since: run.created_at, run: run.id, claimed: opts.claimed, day, scored });
  return {
    run_id: run.id,
    attempt: run.run_attempt,
    workflow: run.name,
    branch: run.head_branch,
    sha: run.head_sha,
    event: run.event,
    conclusion: opts.conclusion || run.conclusion,
    started_at: run.run_started_at || run.created_at,
    finished_at: finished,
    metrics,
    sites,
    spend,
  };
}

async function post(url, record) {
  const key = process.env.DASHBOARD_INGEST_KEY;
  if (!key) throw new Error("DASHBOARD_INGEST_KEY is not set");
  const body = JSON.stringify(record);
  const { time, signature } = await sign(key, body);
  const res = await fetch(new URL("/api/ingest", url), {
    method: "POST",
    headers: { "content-type": "application/json", "x-dashboard-time": time, "x-dashboard-signature": signature },
    body,
  });
  if (!res.ok) throw new Error(`ingest answered ${res.status}: ${(await res.text()).slice(0, 200)}`);
}

async function one(runId, a) {
  const run = ghJson(`repos/${REPO}/actions/runs/${runId}`);
  const { files, earlier, claimed } = runFiles(run);
  const rec = recordFromRun(run, files, { conclusion: a.conclusion, inProgress: a["in-progress"], earlier, claimed });
  const { record, error } = checkRecord(rec);
  if (error) throw new Error(`run ${runId}: ${error}`);
  if (a.dry) console.log(JSON.stringify(record));
  else await post(a.post, record);
  return record;
}

async function main() {
  const a = args(process.argv.slice(2));
  const cmd = a._[0];
  a.post ||= process.env.DASHBOARD_URL;
  if (!a.dry && !a.post) throw new Error("give --post <url> or DASHBOARD_URL");
  if (cmd === "run") {
    const r = await one(Number(a._[1]), a);
    console.log(`DASHBOARD_POST_OK run=${r.run_id} workflow=${JSON.stringify(r.workflow)} metrics=${Object.keys(r.metrics).length} sites=${r.sites.length}`);
    return;
  }
  if (cmd === "backfill") {
    if (!a.since) throw new Error("give --since <date>");
    const branches = (a.branches || "staging,main").split(",");
    const ids = new Set((a.also || "").split(",").filter(Boolean).map(Number));
    for (const branch of branches) for (const id of runsSince(branch, a.since)) ids.add(id);
    let posted = 0;
    let metrics = 0;
    const failed = [];
    for (const id of [...ids].sort()) {
      try {
        const r = await one(id, a);
        posted++;
        metrics += Object.keys(r.metrics).length;
      } catch (e) {
        failed.push(id);
        console.error(`run ${id}: ${e.message}`);
      }
    }
    const line = `runs=${ids.size} posted=${posted} metrics=${metrics} failed=${failed.length}`;
    if (failed.length) throw new Error(`DASHBOARD_BACKFILL_FAIL ${line} ids=${failed.join(",")}`);
    console.log(`DASHBOARD_BACKFILL_OK ${line}`);
    return;
  }
  throw new Error("usage: collect.mjs run <run-id> | backfill --since <date>");
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch((e) => {
    if (process.argv.includes("--soft")) {
      console.log(`::warning title=dashboard::numbers not posted: ${e.message}`);
      process.exit(0);
    }
    console.error(e.message);
    process.exit(1);
  });
}
