// The node's answers (generated.ts, from agent-api.json) read into this package's camel case; what goes the other way
// is args.ts. Each converter takes the wire type, so a field the node renames or drops fails to compile here rather
// than reading as undefined. A field the wire marks required is passed through; one it marks optional (an older node
// leaves it out) reads as null, or is left absent where the public type makes it optional.

import type * as W from "./generated.js";
import type { PrimitiveResult } from "./generated.js";
import { paidUsdc } from "./legacy.js";
import type { AnswerField, AnswerFields, BrowseReply, CallNetwork, CallResult, Cut, DoResult, JudgeResult, Json, LearnedRoute, NetworkOffers, NetworkSkipped, PagesResult, PaymentRefused, ReportResult, Reputation, Route, RouteFailure, Truncated, Whoami } from "./types.js";


/** The value when it is a string, else null: for the wire's optional texts, which an older node may leave out. */
const stringOrNull = (v: unknown): string | null => (typeof v === "string" ? v : null);

function toReputation(r: W.Reputation | undefined): Reputation | undefined {
  if (!r) return undefined;
  return { default: r.default, unverified: r.unverified, countedUses: r.counted_uses, passRate: r.pass_rate, unavailable: r.unavailable, version: r.version };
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
      id: r.id,
      site: "",
      what: "",
      remote: true,
      contributor: r.contributor,
      fee: r.fee,
      ...withoutUndefined({
        listedAs: listed ? { site: listed.site ?? "", what: listed.what ?? "" } : undefined,
        overMax: stringOrNull(r.over_max) ?? undefined,
        reputation: toReputation(r.reputation),
      }),
    };
  }
  return { id: r.id, site: r.site, what: r.what, remote: false, method: r.method, path: r.path, write: r.write, listed: r.listed, yours: r.yours, inputs: r.inputs };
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
  return { routeId: String("route_id" in f ? f.route_id : f.entry_id), error: stringOrNull(f.error) };
}

export function toCallResult<T>(r: W.CallResult): CallResult<T> {
  const paid = paidUsdc(r);
  return {
    ok: r.ok,
    ms: r.ms,
    data: (r.data ?? null) as T | null,
    truncated: toTruncated(r.truncated),
    error: r.error,
    paidUsdc: paid,
    paidUnb: paid,
    possibleCommit: r.possible_commit,
    retry: r.retry,
    // Every call runs on this node: a network route's body is fetched and run here (`network` says where), so the
    // node sends no `remote` on a call.
    remote: false,
    fields: toFields(r.fields),
    ignoredInputs: r.ignored_inputs ?? [],
    inputs: r.inputs ?? null,
    network: r.network ? toCallNetwork(r.network) : null,
  };
}

/** Where a network route's call came from and ran: the listed entry, and whether its body was a copy kept here. */
function toCallNetwork(n: NonNullable<W.CallResult["network"]>): CallNetwork {
  return { entryId: n.entry_id, contentId: n.content_id, contributor: n.contributor, servedBy: n.served_by, cached: n.cached, listedAs: n.listed_as, ranOn: n.ran_on };
}

function toFields(f: W.Fields | null | undefined): AnswerFields | null {
  if (!f) return null;
  return { returned: f.returned, more: f.more.map(toField), moreTotal: f.more_total, whole: f.whole };
}

export function toLearned(r: W.LearnedRoute): LearnedRoute {
  return { routeId: r.route_id, what: r.what, inputs: r.inputs, write: r.write };
}

function toField(f: W.AnswerField): AnswerField {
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
function toEntry(e: W.NetworkEntry) {
  return {
    id: e.id,
    contributor: e.contributor,
    fee: e.fee,
    listedAs: { site: e.listed_as.site, what: e.listed_as.what },
    ...withoutUndefined({ reputation: toReputation(e.reputation) }),
  };
}

type DoWire = PrimitiveResult<"unbrowse_do">;
/** `do`'s answer of one kind. */
export type DoWireAs<H extends DoWire["how"]> = Extract<DoWire, { how: H }>;

/** `do`'s answer for one url, once the client has checked it isn't several pages. */
export function toDoResult<T>(r: Exclude<DoWire, { how: "pages" }>): DoResult<T> {
  if (r.how === "browse") return toBrowseDone(r);
  if (r.how === "network") return toNetworkDone<T>(r);
  return {
    how: r.how,
    route: toRoute(r.route),
    result: toCallResult<T>(r.result),
    pickedBy: stringOrNull(r.picked_by),
    ...toDoSideFields(r),
  };
}

/** The page needs hands: it is open in the node's browser. */
function toBrowseDone(r: DoWireAs<"browse">): DoResult<never> {
  return { how: "browse", site: r.site, page: r.page, why: r.why, next: r.next, ...toDoSideFields(r) };
}

/** Another contributor's route did it. */
function toNetworkDone<T>(r: DoWireAs<"network">): DoResult<T> {
  return { how: "network", entry: toEntry(r.entry), result: toCallResult<T>(r.result), routeFailed: toFailure(r.route_failed), explored: r.explored === true };
}

/** `do`'s answer for several pages, once the client has checked it is one. */
export function toPagesResult<T>(r: DoWireAs<"pages">): PagesResult<T> {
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
    site: r.site,
    output: r.output,
    learned: (r.learned ?? []).map(toLearned),
    routeForGoal: r.route_for_goal ? toLearned(r.route_for_goal) : null,
    note: stringOrNull(r.note),
    owner: r.owner ?? null,
    url: stringOrNull(r.url),
    needsOwner: r.needs_owner === true,
    next: r.next ?? null,
  };
}

export function toReportResult(x: PrimitiveResult<"unbrowse_report">): ReportResult {
  return {
    report: x.report,
    issue: stringOrNull(x.issue),
    newIssue: x.new_issue === true,
    why: stringOrNull(x.why),
    fingerprint: x.fingerprint,
    scrubbed: x.scrubbed,
    contents: x.contents,
  };
}

export function toJudgeResult(x: PrimitiveResult<"unbrowse_judge">): JudgeResult {
  return {
    route: toRoute(x.route),
    wrongPages: x.judged.wrong_pages.map((w) => ({ page: w.page, why: w.why })),
    named: x.judged.named,
    fields: x.judged.fields,
    writes: x.judged.writes,
    next: x.next,
  };
}
