// The node's wire records (generated.ts, from agent-api.json) read into this package's camel case. Each takes the
// wire type, so a field the node renames or drops fails to compile here rather than reading as undefined; the
// fallbacks are for a node older than the manifest.

import { errorFor } from "./errors.js";
import type * as W from "./generated.js";
import type { PrimitiveResult } from "./generated.js";
import { paidUsdc } from "./legacy.js";
import type { AnswerField, AnswerFields, BrowseReply, CallResult, Cut, DoResult, JudgeResult, Json, LearnedRoute, NetworkOffers, NetworkSkipped, PagesResult, PaymentRefused, ReportResult, Reputation, Route, RouteFailure, Truncated, Whoami } from "./types.js";


const str = (v: unknown): string | null => (typeof v === "string" ? v : null);

function toReputation(r: W.Reputation | undefined): Reputation | undefined {
  if (!r) return undefined;
  return { default: r.default === true, unverified: r.unverified !== false, countedUses: Number(r.counted_uses ?? 0), passRate: Number(r.pass_rate ?? 0), unavailable: r.unavailable === true, version: Number(r.version ?? 0) };
}

/** `o` without its undefined values: a field an older node didn't send stays absent rather than reading undefined. */
function present<T extends object>(o: T): Partial<T> {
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
      ...present({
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
    ...present({ method: r.method, path: r.path, write: r.write, listed: r.listed, yours: r.yours, inputs: Array.isArray(r.inputs) ? r.inputs : undefined }),
  };
}

function toSkipped(s: W.NetworkSkipped | undefined): NetworkSkipped | null {
  if (!s || !Array.isArray(s.entries)) return null;
  return { entries: s.entries.map((e) => ({ entryId: String(e.entry_id), feeUsdc: Number(e.fee_usdc) })), maxFetchUsdc: Number(s.max_fetch_usdc), why: str(s.why) ?? "" };
}

function toOffers(o: W.NetworkOffers | undefined): NetworkOffers | null {
  if (!o || !Array.isArray(o.entries)) return null;
  return { entries: o.entries.map((e) => ({ entryId: String(e.entry_id), what: str(e.what) ?? "", feeUsdc: Number(e.fee_usdc) })), next: str(o.next) ?? "" };
}

function toRefused(p: W.PaymentRefused | undefined): PaymentRefused | null {
  if (!p || typeof p !== "object") return null;
  return { entryId: String(p.entry_id ?? ""), error: str(p.error) ?? "", why: str(p.why) ?? "" };
}

function toCut(c: W.Cut): Cut {
  return { at: String(c.at ?? ""), kept: Number(c.kept ?? 0), total: Number(c.total ?? 0), unit: c.unit === "chars" ? "chars" : "items" };
}

function toTruncated(t: W.Truncated | null | undefined): Truncated | null {
  if (!t || typeof t !== "object") return null;
  const cuts = Array.isArray(t.cuts) ? t.cuts.map(toCut) : [];
  return { keptBytes: Number(t.kept_bytes ?? 0), totalBytes: Number(t.total_bytes ?? 0), cuts, whole: str(t.whole), note: str(t.note) ?? "" };
}

export function toFailure(f: W.RouteFailure | undefined): RouteFailure | null {
  if (!f) return null;
  // A network entry that failed is named by its entry; the public shape has one id for either.
  return { routeId: String("route_id" in f ? f.route_id : f.entry_id), error: str(f.error) };
}

export function toCall<T>(r: W.CallResult): CallResult<T> {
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
function toAside(r: { route_failed?: W.RouteFailure; network_skipped?: W.NetworkSkipped; network_offers?: W.NetworkOffers; payment_refused?: W.PaymentRefused }) {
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
    ...present({ reputation: toReputation(e.reputation) }),
  };
}

type DoWire = PrimitiveResult<"unbrowse_do">;
type DoWireAs<H extends DoWire["how"]> = Extract<DoWire, { how: H }>;

/** `do`'s answer for one url. One url asked is never answered as several pages. */
export function toDoResult<T>(r: DoWire): DoResult<T> {
  if (r.how === "pages") throw errorFor("the node answered several pages to one", 0, "unsupported");
  if (r.how === "browse") return toBrowseDone(r);
  if (r.how === "network") return toNetworkDone<T>(r);
  return {
    how: r.how === "learned" ? "learned" : "called",
    route: toRoute(r.route),
    result: toCall<T>(r.result),
    pickedBy: str(r.picked_by),
    ...toAside(r),
  };
}

/** The page needs hands: it is open in the node's browser. */
function toBrowseDone(r: DoWireAs<"browse">): DoResult<never> {
  return { how: "browse", site: r.site ?? "", page: r.page ?? "", why: r.why ?? "", ...toAside(r) };
}

/** Another contributor's route did it. */
function toNetworkDone<T>(r: DoWireAs<"network">): DoResult<T> {
  return { how: "network", entry: toEntry(r.entry), result: toCall<T>(r.result), routeFailed: toFailure(r.route_failed), ...(r.explored === true && { explored: true }) };
}

/** `do`'s answer for several pages. A node from before pages answers one, which can't stand for them. */
export function toPagesResult<T>(r: DoWire): PagesResult<T> {
  if (r.how !== "pages") throw errorFor("this node is from before do's pages: update it, or ask for each page with do", 0, "unsupported");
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
    ...(typeof r.browser_fetch === "boolean" && { browserFetch: r.browser_fetch }),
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
export function given(v: string | undefined): string | undefined {
  return v ? v : undefined;
}
