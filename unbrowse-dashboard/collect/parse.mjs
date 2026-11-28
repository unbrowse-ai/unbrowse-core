// Read a CI run's artifacts into dashboard metrics. Pure: text in, numbers out. Anything unreadable is left out,
// never guessed.

import { BANK_COUNTS, TOP1K_COUNTS } from "../src/lib/record.mjs";

// Which artifacts of which workflow hold numbers. Workflows not listed still get wall-clock and conclusion.
export const ARTIFACTS = {
  // gate-1k-<tree>: the release gate on the top 1,000 sites (UNB-307): a Gate bank run of scope top1k by hand, or Gate 1k
  // (gate-1k.yml) on a push to a release branch, which calls it. gate-bank-top1k-<tree>-<i>of<n>: each shard's results,
  // read for what the shard spent (its verdict is one shard's, never the run's score).
  "Gate bank": [/^gate-bank-(slice|full)-/, /^gate-1k-/, /^gate-bank-top1k-/],
  "Gate 1k": [/^gate-1k-/, /^gate-bank-top1k-/],
  QA: [/^qa-report$/],
  Coverage: [/^coverage-summary-/],
};
export const WORKFLOWS = ["CI", "Coverage", "QA", "Gate bank", "Gate 1k"];

const num = (s) => (s === undefined ? undefined : Number(s));

// gate.py's verdict block: "right 7, set aside 1, confidently wrong 1, honest fail 0, error 0, ...". `counts` names the
// categories to read (BANK_COUNTS, or TOP1K_COUNTS for the top 1,000 sites' verdict).
export function parseVerdict(text, counts = BANK_COUNTS) {
  const line = text.split("\n").find((l) => /\bright \d+, set aside \d+/.test(l));
  if (!line) return null;
  const get = (label) => num(line.match(new RegExp(`\\b${label} (\\d+)`))?.[1]);
  const tasks = num(text.match(/\((?:slice of )?(\d+) tasks/)?.[1]);
  const out = Object.fromEntries(counts.map((c) => [c.key, get(c.label)]));
  if (tasks !== undefined) out.tasks = tasks;
  return Object.fromEntries(Object.entries(out).filter(([, v]) => Number.isFinite(v)));
}

// The client's and the judge's cost of one result line, as numbers.
function costsOf(row) {
  return [row?.meta?.total_cost_usd, row?.judge_meta?.total_cost_usd].filter((c) => typeof c === "number" && Number.isFinite(c));
}

// One result line cut to what parseResultsCost reads (answers and tool traces dropped), or null when it has no cost.
// A full run's results.jsonl runs past what the collector keeps in memory whole; this is what it keeps of each line.
export function resultCostLine(line) {
  let row;
  try {
    row = JSON.parse(line);
  } catch {
    return null;
  }
  if (!costsOf(row).length) return null;
  const slim = identity(row);
  if (row.copied_from_run != null) slim.copied_from_run = String(row.copied_from_run);
  return JSON.stringify(slim);
}

// What makes a result line the line it is, wherever it is read from: its task, when and by which run and attempt it was
// written, and what it cost. The same line in a shard's file and in the file joining the shards reads the same.
function identity(row) {
  const out = {};
  if (typeof row?.id === "string") out.id = row.id;
  if (typeof row?.at === "string") out.at = row.at;
  const by = row?.written_by;
  if (by && by.run != null) out.written_by = { run: String(by.run), attempt: String(by.attempt ?? "1") };
  for (const k of ["meta", "judge_meta"]) {
    const c = row?.[k]?.total_cost_usd;
    if (typeof c === "number" && Number.isFinite(c)) out[k] = { total_cost_usd: c };
  }
  return out;
}

// When a result line was written (run_gate.py's `at`, "2026-11-26T18:12:08+0000"), in ms, or NaN when it says none.
function writtenAt(row) {
  if (typeof row?.at !== "string") return NaN;
  return Date.parse(row.at.replace(/([+-]\d\d)(\d\d)$/, "$1:$2"));
}

// The lines of a results file that are this run's spend, each as [its identity, what it cost]. A line another run wrote
// is that run's spend, which it reports itself, so it is never counted here: one that names its writer (`written_by`,
// run_gate.py write_result) and is not `run`; one the resume step marked copied (`copied_from_run`, run_gate.py keep);
// one written before this run was created (`since`, ms or an ISO time), for a line that says neither. A line that says
// nothing of either is counted.
function ownCostLines(jsonl, { since, run } = {}) {
  const from = typeof since === "string" ? Date.parse(since) : since;
  const out = [];
  for (const line of jsonl.split("\n")) {
    if (!line.trim()) continue;
    let row;
    try {
      row = JSON.parse(line);
    } catch {
      continue;
    }
    if (!row || typeof row !== "object") continue;
    const by = row.written_by?.run;
    if (by != null && run != null && String(by) !== String(run)) continue;
    if (row.copied_from_run != null) continue;
    if (Number.isFinite(from) && writtenAt(row) < from) continue;
    const costs = costsOf(row);
    if (costs.length) out.push([JSON.stringify(identity(row)), costs.reduce((a, b) => a + b, 0)]);
  }
  return out;
}

const cents = (n) => Math.round(n * 10000) / 10000;

// Model spend of one results file: the client's and the judge's cost per task, of the lines that are this run's.
export function parseResultsCost(jsonl, since, run) {
  const lines = ownCostLines(jsonl, { since, run });
  return lines.length ? cents(lines.reduce((t, [, c]) => t + c, 0)) : undefined;
}

// Model spend of a run across all its results files: every line it wrote, each once. One line can sit in several files
// (a shard's and the file joining the shards, the joined file of each attempt of the joining job), so a line counts as
// many times as the one file holding it most often does, never once per file.
export function runCost(texts, opts) {
  const most = new Map();
  for (const text of texts) {
    const here = new Map();
    for (const [key, c] of ownCostLines(text, opts)) here.set(key, { c, n: (here.get(key)?.n ?? 0) + 1 });
    for (const [key, v] of here) if ((most.get(key)?.n ?? 0) < v.n) most.set(key, v);
  }
  if (!most.size) return undefined;
  let total = 0;
  for (const { c, n } of most.values()) total += c * n;
  return cents(total);
}

export function parseQa(verdictText, costText) {
  const out = {};
  try {
    const v = JSON.parse(verdictText);
    if (typeof v.pass === "boolean") out.qa_pass = v.pass ? 1 : 0;
    if (Array.isArray(v.checks)) {
      out.qa_checks_total = v.checks.length;
      out.qa_checks_pass = v.checks.filter((c) => c?.result === "pass").length;
    }
  } catch {}
  if (costText) {
    try {
      const c = JSON.parse(costText).total_cost_usd;
      if (typeof c === "number" && Number.isFinite(c)) out.cost_usd = Math.round(c * 10000) / 10000;
    } catch {}
  }
  return out;
}

export function parseCoverage(text) {
  try {
    const all = JSON.parse(text).rust_all;
    if (Number.isFinite(all?.pct)) return { coverage_pct: all.pct, coverage_covered: all.covered, coverage_total: all.total };
  } catch {}
  return {};
}

// A top 1,000 sites' artifact that measured another build's node: a Gate bank run given `node_ref` (the floor's run on
// the last promoted tag) benchmarks that build's node with this commit's bench, and keeps it as
// gate-1k-<tree>-node-<ref>. Its meta.json says which node it ran; the name says so where there is none.
function onAnotherNode(artifact, files) {
  if (/^gate-1k-[^/]*-node-/.test(artifact)) return true;
  const meta = Object.keys(files).find((p) => p.startsWith(`${artifact}/`) && /(?:^|\/)meta\.json$/.test(p));
  if (!meta) return false;
  try {
    const ref = JSON.parse(files[meta]).node_ref;
    return typeof ref === "string" && ref !== "";
  } catch {
    return false;
  }
}

// files: { "<artifact name>/<path inside>": text }, oldest artifact first (the collector reads them as
// "<name>/<id>/<path>"): where one file is read for a score, the newest is. `since` and `run`: when the run was created and
// its id (see ownCostLines). `scored(path)`: whether a file may be read for a score (the collector's: it is the newest
// attempt's); spend is read from every file. Returns { metrics, sites }.
export function metricsFrom(workflow, files, { since, run, scored = () => true } = {}) {
  const metrics = {};
  let sites = [];
  const find = (re) => Object.keys(files).filter((p) => re.test(p));
  const findScored = (re) => find(re).filter(scored);
  if (workflow === "Gate bank" || workflow === "Gate 1k") {
    for (const p of findScored(/^(?:gate-bank-(?:slice|full)|gate-1k)-[^/]+\/(?:.*\/)?verdict\.md$/)) {
      const scope = p.startsWith("gate-1k-") ? "top1k" : p.startsWith("gate-bank-full-") ? "full" : "slice";
      // Another build's verdict is not this run's branch or commit's score; its spend below is still this run's.
      if (scope === "top1k" && onAnotherNode(p.slice(0, p.indexOf("/")), files)) continue;
      const v = parseVerdict(files[p], scope === "top1k" ? TOP1K_COUNTS : BANK_COUNTS);
      if (v) for (const [k, n] of Object.entries(v)) metrics[`${scope}_${k}`] = n;
    }
    // Every attempt's every results file: the shards' (gate-bank-top1k-*, there even when the job joining them failed),
    // the joined gate-1k-<tree>, a slice's or the whole bank's. Each line is counted once (runCost).
    const cost = runCost(find(/^(?:gate-bank-(?:slice|full|top1k)|gate-1k)-[^/]+\/(?:.*\/)?results\.jsonl$/).map((p) => files[p]), { since, run });
    if (cost !== undefined) metrics.cost_usd = Math.round(cost * 10000) / 10000;
  } else if (workflow === "QA") {
    const v = findScored(/^qa-report\/(?:.*\/)?qa-verdict\.json$/).at(-1);
    const c = findScored(/^qa-report\/(?:.*\/)?qa-cost\.json$/).at(-1);
    if (v) Object.assign(metrics, parseQa(files[v], c ? files[c] : ""));
  } else if (workflow === "Coverage") {
    const s = findScored(/^coverage-summary-[^/]+\/(?:.*\/)?coverage-summary\.json$/).at(-1);
    if (s) Object.assign(metrics, parseCoverage(files[s]));
  }
  return { metrics, sites };
}
