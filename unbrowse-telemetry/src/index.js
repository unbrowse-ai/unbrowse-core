// The telemetry worker: takes batches of usage events from nodes and keeps them in D1 for aggregate queries, and
// relays agents' bug reports to GitHub issues.
//
//   POST /v1/events   {"events": [{"event": "tool_call", "version": "1.4.2", "os": "macos", "install_id": "…",
//                                  "tool": "unbrowse_do", "outcome": "ok", "duration_ms": 120}]}
//   POST /v1/reports  {"kind": "wrong_data", "summary": "…", "expected": "…", "got": "…", "version": "1.4.2", …}
//
// A batch is kept whole or refused whole (400): every event must hold the allowed fields only, each value from its
// list or of its shape (./schema.js). Nothing else about the request is kept: not the caller's IP address, its
// headers, its country or the exact time. An event's row holds its own fields and the hour it arrived.

import { checkBatch, MAX_BODY_BYTES } from "./schema.js";
import * as report from "./report.js";

const COLUMNS = ["event", "version", "os", "install_id", "tool", "outcome", "duration_ms", "error_class"];
const INSERT = `INSERT INTO events (received_hour, ${COLUMNS.join(", ")}) VALUES (?, ${COLUMNS.map(() => "?").join(", ")})`;

function answer(status, body) {
  return new Response(body === undefined ? null : JSON.stringify(body), {
    status,
    headers: body === undefined ? {} : { "content-type": "application/json" },
  });
}

/** Whether the request says its body is JSON. */
function isJson(request) {
  return (request.headers.get("content-type") || "").toLowerCase().startsWith("application/json");
}

/** The request's body as text, or null when it is longer than `limit` bytes. */
async function readCapped(request, limit) {
  const declared = Number(request.headers.get("content-length"));
  if (Number.isFinite(declared) && declared > limit) return null;
  if (!request.body) return "";
  const reader = request.body.getReader();
  const chunks = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > limit) {
      await reader.cancel();
      return null;
    }
    chunks.push(value);
  }
  const all = new Uint8Array(size);
  let at = 0;
  for (const c of chunks) {
    all.set(c, at);
    at += c.byteLength;
  }
  return new TextDecoder().decode(all);
}

/** The start of the hour `now` is in, in Unix seconds. */
export function hourOf(now) {
  return Math.floor(now / 3_600_000) * 3600;
}

export async function handle(request, env, now = Date.now(), fetcher = (url, init) => fetch(url, init)) {
  const { pathname } = new URL(request.url);
  if (pathname === "/v1/reports") return relay(request, env, now, fetcher);
  if (pathname !== "/v1/events") return answer(404, { error: "not found" });
  if (request.method !== "POST") return answer(405, { error: "POST a batch of events" });
  if (!isJson(request)) return answer(415, { error: "send JSON" });
  const text = await readCapped(request, MAX_BODY_BYTES);
  if (text === null) return answer(413, { error: `at most ${MAX_BODY_BYTES} bytes a batch` });
  let body;
  try {
    body = JSON.parse(text);
  } catch {
    return answer(400, { error: "not JSON" });
  }
  const { events, error } = checkBatch(body);
  if (error) return answer(400, { error });
  const hour = hourOf(now);
  const insert = env.TELEMETRY_DB.prepare(INSERT);
  try {
    await env.TELEMETRY_DB.batch(events.map((e) => insert.bind(hour, ...COLUMNS.map((c) => e[c] ?? null))));
  } catch {
    return answer(503, { error: "not kept; the node drops it" });
  }
  return answer(204);
}

// ---- bug reports ----
//
// A report becomes an issue in REPORTS_REPO (unbrowse-ai/unbrowse), filed with GITHUB_TOKEN, a Worker secret. Its text
// is scrubbed again here (./report.js), whatever the node did. Reports of one problem (one fingerprint) share one
// issue: the first opens it, later ones bump its count and comment at most once a day. D1 keeps the fingerprint, its
// issue and its counts, and a count of reports per install per day under a hash of the install id and the day; never
// a report's text, which lives only in the public issue.

const DAY_MS = 86_400_000;
const REPO = "unbrowse-ai/unbrowse";
const GITHUB_API = "https://api.github.com";

const BUMP = `INSERT INTO report_limits (key, day, count) VALUES (?, ?, 1)
  ON CONFLICT (key) DO UPDATE SET count = count + 1 RETURNING count`;
const CLAIM = `INSERT INTO report_issues (fingerprint, kind, issue_number, issue_url, reports, first_day, last_day, last_comment_day)
  VALUES (?, ?, 0, '', 1, ?, ?, -1)
  ON CONFLICT (fingerprint) DO UPDATE SET reports = reports + 1, last_day = excluded.last_day
  RETURNING issue_number, issue_url, reports, last_comment_day`;

/** A POST to the repository's issues API, with the Worker's token. */
function github(env, fetcher, path, body) {
  return fetcher(`${env.GITHUB_API || GITHUB_API}/repos/${env.REPORTS_REPO || REPO}${path}`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${env.GITHUB_TOKEN}`,
      accept: "application/vnd.github+json",
      "content-type": "application/json",
      "user-agent": "unbrowse-report-relay",
      "x-github-api-version": "2022-11-28",
    },
    body: JSON.stringify(body),
  });
}

async function relay(request, env, now, fetcher) {
  if (request.method !== "POST") return answer(405, { error: "POST a report" });
  if (!isJson(request)) return answer(415, { error: "send JSON" });
  const text = await readCapped(request, report.MAX_BODY_BYTES);
  if (text === null) return answer(413, { error: `at most ${report.MAX_BODY_BYTES} bytes a report` });
  let body;
  try {
    body = JSON.parse(text);
  } catch {
    return answer(400, { error: "not JSON" });
  }
  const why = report.check(body);
  if (why) return answer(400, { error: why });
  if (!env.GITHUB_TOKEN || !env.TELEMETRY_DB) return answer(503, { error: "reports aren't taken yet; the node keeps it and tries later" });

  const r = report.publicReport(body);
  const fp = await report.fingerprint(r);
  const day = Math.floor(now / DAY_MS);
  const db = env.TELEMETRY_DB;
  try {
    // Yesterday's counts, and a claim on a new issue that never got its number, are dropped.
    await db.batch([
      db.prepare("DELETE FROM report_limits WHERE day < ?").bind(day),
      db.prepare("DELETE FROM report_issues WHERE issue_number = 0 AND first_day < ?").bind(day),
    ]);
    const mine = await db.prepare(BUMP).bind(await report.sha256hex(`${body.install_id}:${day}`), day).first();
    if (mine.count > report.PER_INSTALL_PER_DAY) {
      return answer(429, { error: `at most ${report.PER_INSTALL_PER_DAY} reports an install a day` });
    }
    const row = await db.prepare(CLAIM).bind(fp, r.kind, day, day).first();
    if (row.reports === 1) {
      const filed = await db.prepare(BUMP).bind(`issues:${day}`, day).first();
      const opened = filed.count <= report.NEW_ISSUES_PER_DAY ? await github(env, fetcher, "/issues", { title: report.title(r), body: report.issueBody(r, fp), labels: ["agent-report", r.kind] }).catch(() => null) : null;
      const issue = opened && opened.ok ? await opened.json().catch(() => null) : null;
      if (!issue || !Number.isSafeInteger(issue.number)) {
        await db.prepare("DELETE FROM report_issues WHERE fingerprint = ? AND issue_number = 0").bind(fp).run();
        return filed.count > report.NEW_ISSUES_PER_DAY
          ? answer(429, { error: "the relay has opened as many issues as it opens in a day; the node tries tomorrow" })
          : answer(502, { error: "GitHub didn't take the issue; the node tries later" });
      }
      await db.prepare("UPDATE report_issues SET issue_number = ?, issue_url = ?, last_comment_day = ? WHERE fingerprint = ?").bind(issue.number, issue.html_url, day, fp).run();
      return answer(201, { issue: issue.html_url, number: issue.number, new: true, reports: 1, fingerprint: fp });
    }
    if (row.issue_number === 0) return answer(202, { issue: null, new: false, reports: row.reports, fingerprint: fp });
    if (row.last_comment_day < day) {
      const commented = await github(env, fetcher, `/issues/${row.issue_number}/comments`, { body: report.seenAgainBody(r, row.reports) }).catch(() => null);
      if (commented && commented.ok) {
        await db.prepare("UPDATE report_issues SET last_comment_day = ? WHERE fingerprint = ?").bind(day, fp).run();
      }
    }
    return answer(200, { issue: row.issue_url, number: row.issue_number, new: false, reports: row.reports, fingerprint: fp });
  } catch {
    return answer(503, { error: "not kept; the node tries later" });
  }
}

export default {
  fetch(request, env) {
    return handle(request, env);
  },
};
