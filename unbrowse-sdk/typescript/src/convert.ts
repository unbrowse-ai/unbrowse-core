// The node's wire records (generated.ts, from agent-api.json) read into this package's camel case. Each takes the
// wire type, so a field the node renames or drops fails to compile here rather than reading as undefined; the
// fallbacks are for a node older than the manifest.

import { errorFor } from "./errors.js";
import type * as W from "./generated.js";
import type { PrimitiveArgs, PrimitiveResult } from "./generated.js";
import { paidUsdc } from "./legacy.js";
import type { AnswerField, AnswerFields, BrowseReply, CallResult, Cut, DoResult, JudgeResult, Json, LearnedRoute, NetworkOffers, NetworkSkipped, PagesResult, PaymentRefused, ReportResult, Reputation, Route, RouteFailure, Truncated, Whoami } from "./types.js";


const str = (v: unknown): string | null => (typeof v === "string" ? v : null);

function toReputation(r: W.Reputation | undefined): Reputation | undefined {
  if (!r) return undefined;
  return { default: r.default === true, unverified: r.unverified !== false, countedUses: Number(r.counted_uses ?? 0), passRate: Number(r.pass_rate ?? 0), unavailable: r.unavailable === true, version: Number(r.version ?? 0) };
}

/** `o` without its undefined values: a field an older node didn't send stays absent rather than reading undefined. */
function withoutUndefined<T extends object>(o: T): Partial<T> {
  return Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined)) as Partial<T>;
}

export function toRoute(r: W.Route): Route {
  if ("remote" in r) {
    // Another node's site and goal are its lister's words, unchecked: the node keeps them under `listed_as`, never
    // under the keys its own routes are described by, and so does this.
    const listed = r.listed_as;
    return {
      id: String(r.id),
      site: "",
      what: "",
      remote: true,
      contributor: r.contributor,
      fee: r.fee,
      ...withoutUndefined({
        listedAs: listed ? { site: listed.site ?? "", what: listed.what ?? "" } : undefined,
        overMax: str(r.over_max) ?? undefined,
        reputation: toReputation(r.reputation),
      }),
    };
  }
  return {
    id: String(r.id),
    site: r.site ?? "",
    what: r.what ?? "",
    remote: false,
    ...withoutUndefined({ method: r.method, path: r.path, write: r.write, listed: r.listed, yours: r.yours, inputs: Array.isArray(r.inputs) ? r.inputs : undefined }),
  };
}

// The records below are read as agent-api.json types them: each is absent from a node from before it, never sent
// part-filled, so only its presence is checked.

function toSkipped(s: W.NetworkSkipped | undefined): NetworkSkipped | null {
  if (!s) return null;
  return { entries: s.entries.map((e) => ({ entryId: e.entry_id, feeUsdc: e.fee_usdc })), maxFetchUsdc: s.max_fetch_usdc, why: s.why };
}

function toOffers(o: W.NetworkOffers | undefined): NetworkOffers | null {
  if (!o) return null;
  return { entries: o.entries.map((e) => ({ entryId: e.entry_id, what: e.what, feeUsdc: e.fee_usdc })), next: o.next };
}

function toRefused(p: W.PaymentRefused | undefined): PaymentRefused | null {
  if (!p) return null;
  return { entryId: p.entry_id, error: p.error, why: p.why };
}

function toCut(c: W.Cut): Cut {
  return { at: c.at, kept: c.kept, total: c.total, unit: c.unit };
}

function toTruncated(t: W.Truncated | null | undefined): Truncated | null {
  if (!t) return null;
  return { keptBytes: t.kept_bytes, totalBytes: t.total_bytes, cuts: t.cuts.map(toCut), whole: t.whole, note: t.note };
}

export function toFailure(f: W.RouteFailure | undefined): RouteFailure | null {
  if (!f) return null;
  // A network entry that failed is named by its entry; the public shape has one id for either.
  return { routeId: String("route_id" in f ? f.route_id : f.entry_id), error: str(f.error) };
}

export function toCallResult<T>(r: W.CallResult): CallResult<T> {
  const paid = paidUsdc(r);
  return {
    ok: r.ok === true,
    ms: r.ms ?? 0,
    data: (r.data ?? null) as T | null,
    truncated: toTruncated(r.truncated),
    error: str(r.error),
    paidUsdc: paid,
    paidUnb: paid,
    possibleCommit: r.possible_commit === true,
    retry: r.retry ?? null,
    // Every call runs on this node: a network route's body is fetched and run here (`network.ran_on` says so), so
    // the node sends no `remote` on a call.
    remote: false,
    fields: toFields(r.fields),
  };
}

function toFields(f: W.Fields | null | undefined): AnswerFields | null {
  if (!f) return null;
  return { returned: f.returned ?? [], more: (f.more ?? []).map(toField), moreTotal: f.more_total ?? 0, whole: f.whole === true };
}

export const inputStrings = (inputs: Record<string, string | number | boolean>) => Object.fromEntries(Object.entries(inputs).map(([k, v]) => [k, String(v)]));

export function toLearned(r: W.LearnedRoute): LearnedRoute {
  return { routeId: r.route_id, what: r.what ?? "", inputs: r.inputs ?? [], write: r.write === true };
}

function toField(f: { path: string; kind: string; example?: string }): AnswerField {
  return { path: f.path, kind: f.kind, ...(f.example !== undefined && { example: f.example }) };
}

/** What a `do` answer says beside its result: the route that failed first, and the network's routes passed over. */
function toDoSideFields(r: { route_failed?: W.RouteFailure; network_skipped?: W.NetworkSkipped; network_offers?: W.NetworkOffers; payment_refused?: W.PaymentRefused }) {
  return {
    routeFailed: toFailure(r.route_failed),
    networkSkipped: toSkipped(r.network_skipped),
    networkOffers: toOffers(r.network_offers),
    paymentRefused: toRefused(r.payment_refused),
  };
}

/** The other contributor's entry a `network` answer ran. */
function toEntry(wire: W.NetworkEntry | undefined) {
  const e: Partial<W.NetworkEntry> = wire ?? {};
  const listed: Partial<W.NetworkEntry["listed_as"]> = e.listed_as ?? {};
  return {
    id: String(e.id ?? ""),
    contributor: e.contributor ?? "",
    fee: Number(e.fee ?? 0),
    listedAs: { site: listed.site ?? "", what: listed.what ?? "" },
    ...withoutUndefined({ reputation: toReputation(e.reputation) }),
  };
}

/** The status of an answer a converter reads: the transport hands over only answers the node gave as OK. */
const ANSWERED = 200;

type DoWire = PrimitiveResult<"unbrowse_do">;
type DoWireAs<H extends DoWire["how"]> = Extract<DoWire, { how: H }>;

/** `do`'s answer for one url. One url asked is never answered as several pages. */
export function toDoResult<T>(r: DoWire): DoResult<T> {
  if (r.how === "pages") throw errorFor("the node answered several pages to one", ANSWERED, "bad_response", r);
  if (r.how === "browse") return toBrowseDone(r);
  if (r.how === "network") return toNetworkDone<T>(r);
  return {
    how: r.how,
    route: toRoute(r.route),
    result: toCallResult<T>(r.result),
    pickedBy: str(r.picked_by),
    ...toDoSideFields(r),
  };
}

/** The page needs hands: it is open in the node's browser. */
function toBrowseDone(r: DoWireAs<"browse">): DoResult<never> {
  return { how: "browse", site: r.site ?? "", page: r.page ?? "", why: r.why ?? "", ...toDoSideFields(r) };
}

/** Another contributor's route did it. */
function toNetworkDone<T>(r: DoWireAs<"network">): DoResult<T> {
  return { how: "network", entry: toEntry(r.entry), result: toCallResult<T>(r.result), routeFailed: toFailure(r.route_failed), ...(r.explored === true && { explored: true }) };
}

/** `do`'s answer for several pages. A node from before pages answers one, which can't stand for them. */
export function toPagesResult<T>(r: DoWire): PagesResult<T> {
  // The node ran `do` for the goal before answering in its older shape: the status says it answered.
  if (r.how !== "pages") throw errorFor("this node is from before do's pages: update it, or ask for each page with do", ANSWERED, "unsupported", r);
  return {
    ms: r.ms,
    count: r.count,
    pages: r.pages.map((p) => ({
      url: p.url,
      how: p.how,
      ms: p.ms,
      ok: p.ok,
      routeId: p.route_id ?? null,
      data: (p.data ?? null) as T | null,
      error: p.error ?? null,
      why: p.why ?? null,
      routeFailed: toFailure(p.route_failed),
    })),
    fields: Object.fromEntries(Object.entries(r.fields).map(([id, f]) => [id, f.map(toField)])),
    pending: r.pending ?? [],
  };
}

export function toWhoami(r: PrimitiveResult<"unbrowse_whoami">): Whoami {
  return {
    agent: r.agent,
    address: r.address,
    node: r.node,
    ...(r.browser !== undefined && { browser: r.browser }),
    ...(typeof r.browser_fetch === "boolean" && { fetchesBrowser: r.browser_fetch, browserFetch: r.browser_fetch }),
  };
}

export function toBrowseReply(r: PrimitiveResult<"unbrowse_browse">): BrowseReply {
  return {
    site: r.site ?? "",
    output: r.output ?? "",
    learned: (r.learned ?? []).map(toLearned),
    routeForGoal: r.route_for_goal ? toLearned(r.route_for_goal) : null,
    note: str(r.note),
    owner: r.owner === "done" || r.owner === "declined" || r.owner === "no_answer" ? r.owner : null,
    url: str(r.url),
    needsOwner: r.needs_owner === true,
    next: Array.isArray(r.next) ? r.next.filter((x: unknown): x is string => typeof x === "string") : null,
  };
}

export function toReportResult(x: PrimitiveResult<"unbrowse_report">): ReportResult {
  return {
    report: x.report,
    issue: str(x.issue),
    newIssue: x.new_issue === true,
    why: str(x.why),
    fingerprint: x.fingerprint ?? "",
    scrubbed: x.scrubbed ?? {},
    contents: (x.contents ?? null) as Json,
  };
}

export function toJudgeResult(x: PrimitiveResult<"unbrowse_judge">): JudgeResult {
  return {
    route: toRoute(x.route),
    wrongPages: (x.judged?.wrong_pages ?? []).map((w) => ({ page: w.page, why: w.why })),
    named: x.judged?.named === true,
    fields: x.judged?.fields ?? [],
    writes: x.judged?.writes === true,
    next: x.next ?? "",
  };
}

/** An optional text left empty isn't sent: the node would read it as given. */
export function omitEmpty<S extends string>(v: S | undefined): S | undefined {
  return v ? v : undefined;
}

/** Fields asked for, sent only when there are some: an empty list would ask for none. */
export function fieldsArg(fields: string[] | undefined): string[] | undefined {
  return fields?.length ? fields : undefined;
}

type ReportTool = NonNullable<PrimitiveArgs<"unbrowse_report">["tool"]>;
const REPORT_TOOLS = new Set<string>(["unbrowse_search", "unbrowse_do", "unbrowse_browse", "unbrowse_logins", "unbrowse_call", "unbrowse_whoami"] satisfies ReportTool[]);

/**
 * The tool a report names, as the node takes it: `do` and `unbrowse_do` are both `unbrowse_do`. A name this client
 * doesn't know is sent as given, for the node to take or refuse.
 */
export function reportTool(tool: string | undefined): ReportTool | undefined {
  if (!tool) return undefined;
  const full = tool.startsWith("unbrowse_") ? tool : `unbrowse_${tool}`;
  return (REPORT_TOOLS.has(full) ? full : tool) as ReportTool;
}
