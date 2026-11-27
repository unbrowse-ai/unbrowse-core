// Read a CI run's artifacts into dashboard metrics. Pure: text in, numbers out. Anything unreadable is left out,
// never guessed.

import { BANK_COUNTS, TOP1K_COUNTS } from "../src/lib/record.mjs";

// Which artifacts of which workflow hold numbers. Workflows not listed still get wall-clock and conclusion.
export const ARTIFACTS = {
  // gate-1k-<tree>: the release gate on the top 1,000 sites (UNB-307): a Gate bank run of scope top1k by hand, or Gate 1k
  // (gate-1k.yml) on a push to a release branch, which calls it.
  "Gate bank": [/^gate-bank-(slice|full)-/, /^gate-1k-/],
  "Gate 1k": [/^gate-1k-/],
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
  const slim = {};
  for (const k of ["meta", "judge_meta"]) {
    const c = row?.[k]?.total_cost_usd;
    if (typeof c === "number" && Number.isFinite(c)) slim[k] = { total_cost_usd: c };
  }
  return JSON.stringify(slim);
}

// Model spend of a bank run: the client's and the judge's cost per task.
export function parseResultsCost(jsonl) {
  let total = 0;
  let seen = 0;
  for (const line of jsonl.split("\n")) {
    if (!line.trim()) continue;
    let row;
    try {
      row = JSON.parse(line);
    } catch {
      continue;
    }
    for (const c of costsOf(row)) {
      total += c;
      seen++;
    }
  }
  return seen ? Math.round(total * 10000) / 10000 : undefined;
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

// files: { "<artifact name>/<path inside>": text }. Returns { metrics, sites }.
export function metricsFrom(workflow, files) {
  const metrics = {};
  let sites = [];
  const find = (re) => Object.keys(files).filter((p) => re.test(p));
  if (workflow === "Gate bank" || workflow === "Gate 1k") {
    for (const p of find(/^(?:gate-bank-(?:slice|full)|gate-1k)-[^/]+\/(?:.*\/)?verdict\.md$/)) {
      const scope = p.startsWith("gate-1k-") ? "top1k" : p.startsWith("gate-bank-full-") ? "full" : "slice";
      const v = parseVerdict(files[p], scope === "top1k" ? TOP1K_COUNTS : BANK_COUNTS);
      if (v) for (const [k, n] of Object.entries(v)) metrics[`${scope}_${k}`] = n;
    }
    let cost;
    for (const p of find(/^(?:gate-bank-(?:slice|full)|gate-1k)-[^/]+\/(?:.*\/)?results\.jsonl$/)) {
      const c = parseResultsCost(files[p]);
      if (c !== undefined) cost = (cost ?? 0) + c;
    }
    if (cost !== undefined) metrics.cost_usd = Math.round(cost * 10000) / 10000;
  } else if (workflow === "QA") {
    const v = find(/^qa-report\/(?:.*\/)?qa-verdict\.json$/)[0];
    const c = find(/^qa-report\/(?:.*\/)?qa-cost\.json$/)[0];
    if (v) Object.assign(metrics, parseQa(files[v], c ? files[c] : ""));
  } else if (workflow === "Coverage") {
    const s = find(/^coverage-summary-[^/]+\/(?:.*\/)?coverage-summary\.json$/)[0];
    if (s) Object.assign(metrics, parseCoverage(files[s]));
  }
  return { metrics, sites };
}
