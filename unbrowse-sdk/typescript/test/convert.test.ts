// The node's answers read into the package's own shapes, one converter at a time: today's records as agent-api.json
// types them (each fixture `satisfies` its wire type, so a stale one fails to compile), and an older node's, missing
// the optional fields it didn't send yet.
import { test } from "node:test";
import assert from "node:assert/strict";
import { toBrowseReply, toCallResult, toDoResult, toFailure, toPagesResult, toRoute, toWhoami, type DoWireAs } from "../src/convert.js";
import type * as W from "../src/generated.js";
import type { PrimitiveResult } from "../src/generated.js";
import { paidUsdc, warnIgnored } from "../src/legacy.js";
import type { CallResult, DoResult, Route } from "../src/types.js";

const REPUTATION = { default: true, unverified: false, counted_uses: 12, pass_rate: 0.9, unavailable: false, version: 3 } satisfies W.Reputation;
const LOCAL = { id: "hn-search", site: "hn.algolia.com", what: "search HN stories", method: "GET", path: "/api/v1/search", write: false, listed: true, yours: true, inputs: [{ name: "q", default: "rust", secret: false, kind: "text" as const }] } satisfies W.Route;
const REMOTE = { id: "0xabc", remote: true, contributor: "0xdef", fee: 0.02, listed_as: { site: "air.example", what: "search flights" }, unverified: "listed, not checked", over_max: "over the owner's maximum", reputation: REPUTATION } satisfies W.Route;
const CALL = { ok: true, ms: 212, data: { hits: [] }, error: null, paid_usdc: 0.02, paid_unb: 0.02, possible_commit: false, retry: "as_is", truncated: null } satisfies W.CallResult;
const ENTRY = { id: "0x5", contributor: "0xdef", fee: 0.02, listed_as: { site: "air.example", what: "flights" }, reputation: REPUTATION } satisfies W.NetworkEntry;

/** An older node's record: an optional field today's wire type allows it may not have sent. */
const older = <T>(r: object) => r as T;

test("a local route reads as the node describes it, its inputs with their kind", () => {
  const expected: Route = { id: "hn-search", site: "hn.algolia.com", what: "search HN stories", remote: false, method: "GET", path: "/api/v1/search", write: false, listed: true, yours: true, inputs: [{ name: "q", default: "rust", secret: false, kind: "text" }] };
  assert.deepEqual(toRoute(LOCAL), expected);
});

test("another node's route keeps its lister's words apart from the keys its own routes use", () => {
  const r = toRoute(REMOTE);
  assert.deepEqual([r.id, r.site, r.what, r.remote], ["0xabc", "", "", true], "never under site and what");
  assert.deepEqual(r.listedAs, { site: "air.example", what: "search flights" });
  assert.deepEqual([r.contributor, r.fee, r.overMax], ["0xdef", 0.02, "over the owner's maximum"]);
  assert.deepEqual(r.reputation, { default: true, unverified: false, countedUses: 12, passRate: 0.9, unavailable: false, version: 3 });
  const { over_max: _, ...within } = REMOTE;
  assert.ok(!("overMax" in toRoute(within)), "a route within the maximum names none");
});

test("a call reads as the client's CallResult", () => {
  const expected: CallResult = { ok: true, ms: 212, data: { hits: [] }, truncated: null, error: null, paidUsdc: 0.02, paidUnb: 0.02, possibleCommit: false, retry: "as_is", remote: false, fields: null, ignoredInputs: [], inputs: null, network: null };
  assert.deepEqual(toCallResult(CALL), expected);
  const fields = toCallResult({ ...CALL, fields: { returned: ["a"], more: [{ path: "b", kind: "text" }, { path: "c", kind: "long text", example: "x…" }], more_total: 2, whole: false } });
  assert.deepEqual(fields.fields, { returned: ["a"], more: [{ path: "b", kind: "text" }, { path: "c", kind: "long text", example: "x…" }], moreTotal: 2, whole: false });
  const cut = toCallResult({ ...CALL, truncated: { kept_bytes: 10, total_bytes: 99, cuts: [{ at: "/items", kept: 2, total: 9, unit: "items" }], whole: null, note: "cut" } });
  assert.deepEqual(cut.truncated, { keptBytes: 10, totalBytes: 99, cuts: [{ at: "/items", kept: 2, total: 9, unit: "items" }], whole: null, note: "cut" });
});

test("a call says which inputs it left out, which it takes, and where a network route ran", () => {
  const network = { entry_id: "0xe", content_id: "0xc", contributor: "0xdef", served_by: null, cached: true, listed_as: "search flights", ran_on: "this node" };
  const r = toCallResult({ ...CALL, ignored_inputs: ["page"], inputs: ["q"], network });
  assert.deepEqual([r.ignoredInputs, r.inputs], [["page"], ["q"]]);
  assert.deepEqual(r.network, { entryId: "0xe", contentId: "0xc", contributor: "0xdef", servedBy: null, cached: true, listedAs: "search flights", ranOn: "this node" });
});

test("what a call paid is paid_usdc, else the paid_unb an older node sends instead", () => {
  assert.equal(paidUsdc({ paid_usdc: 0.1, paid_unb: 9 }), 0.1);
  assert.equal(paidUsdc({ paid_usdc: null, paid_unb: 0.3 }), 0.3);
  assert.equal(paidUsdc({ paid_unb: 0 }), 0);
  assert.equal(paidUsdc({}), null);
  const r = toCallResult(older<W.CallResult>({ ...CALL, paid_usdc: undefined, paid_unb: 0.5 }));
  assert.deepEqual([r.paidUsdc, r.paidUnb], [0.5, 0.5], "paid_unb alone is the amount, in USDC");
});

type OneUrl = Exclude<PrimitiveResult<"unbrowse_do">, { how: "pages" }>;

test("do's answer reads by how it went, each with what came beside it", () => {
  const called = toDoResult(older<OneUrl>({ how: "called", route: LOCAL, result: CALL, picked_by: "judge", route_failed: { entry_id: "0x1", error: null }, network_offers: { entries: [{ entry_id: "0x2", what: "x", fee_usdc: 0.01 }], next: "call it" } }));
  assert.equal(called.how, "called");
  assert.deepEqual([called.route.id, called.pickedBy], ["hn-search", "judge"]);
  assert.deepEqual(called.routeFailed, { routeId: "0x1", error: null }, "a network entry that failed is named by its entry");
  assert.deepEqual(called.networkOffers, { entries: [{ entryId: "0x2", what: "x", feeUsdc: 0.01 }], next: "call it" });
  assert.deepEqual([called.networkSkipped, called.paymentRefused], [null, null]);

  const learned = toDoResult({ how: "learned", route: LOCAL, result: CALL, payment_refused: { entry_id: "0x3", error: "over the daily limit", why: "raise it" } });
  assert.equal(learned.how, "learned");
  assert.deepEqual(learned.paymentRefused, { entryId: "0x3", error: "over the daily limit", why: "raise it" });

  const browse = toDoResult({ how: "browse", site: "chat.example", page: "- textbox", why: "no call answers it", next: "drive it with unbrowse_browse", network_skipped: { entries: [{ entry_id: "0x4", fee_usdc: 0.4 }], max_fetch_usdc: 0.05, why: "too dear" } });
  const expected: DoResult = { how: "browse", site: "chat.example", page: "- textbox", why: "no call answers it", next: "drive it with unbrowse_browse", routeFailed: null, networkSkipped: { entries: [{ entryId: "0x4", feeUsdc: 0.4 }], maxFetchUsdc: 0.05, why: "too dear" }, networkOffers: null, paymentRefused: null };
  assert.deepEqual(browse, expected);

  const network = toDoResult({ how: "network", entry: ENTRY, result: CALL, explored: true });
  assert.equal(network.how, "network");
  assert.deepEqual(network.entry, { id: "0x5", contributor: "0xdef", fee: 0.02, listedAs: { site: "air.example", what: "flights" }, reputation: toRoute(REMOTE).reputation });
  assert.equal(network.explored, true);
  const unexplored = toDoResult({ how: "network", entry: ENTRY, result: CALL });
  assert.ok(unexplored.how === "network" && unexplored.explored === false, "explored is always said");
});

test("several pages read each as its own answer, with the fields their routes can add", () => {
  const wire: DoWireAs<"pages"> = {
    how: "pages",
    ms: 900,
    count: { called: 1, browse: 1 },
    pages: [
      { url: "https://a.example/1", how: "called", ms: 300, ok: true, route_id: "r1", data: { n: 1 } },
      { url: "https://a.example/2", how: "browse", ms: 600, ok: false, why: "needs a click", route_failed: { route_id: "r0", error: "404" } },
    ],
    fields: { r1: [{ path: "items[].title", kind: "text", example: "x" }] },
  };
  const r = toPagesResult(wire);
  assert.deepEqual(r.pages, [
    { url: "https://a.example/1", how: "called", ms: 300, ok: true, routeId: "r1", data: { n: 1 }, error: null, why: null, routeFailed: null },
    { url: "https://a.example/2", how: "browse", ms: 600, ok: false, routeId: null, data: null, error: null, why: "needs a click", routeFailed: { routeId: "r0", error: "404" } },
  ]);
  assert.deepEqual(r.fields, { r1: [{ path: "items[].title", kind: "text", example: "x" }] });
  assert.deepEqual([r.ms, r.count, r.pending], [900, { called: 1, browse: 1 }, []], "pending: none, from a node from before it");
});

test("whoami and a browse reply read what the node sent, and an older node's without what it didn't", () => {
  assert.deepEqual(toWhoami({ agent: "a", address: "0x1", node: "n", browser: "present", browser_fetch: true }), { agent: "a", address: "0x1", node: "n", browser: "present", fetchesBrowser: true, browserFetch: true });
  assert.deepEqual(toWhoami({ agent: "a", address: "0x1", node: "n" }), { agent: "a", address: "0x1", node: "n" });
  const b = toBrowseReply({ site: "x.example", output: "ok", owner: "done", next: ["snapshot"], needs_owner: true, learned: [{ route_id: "r", what: "w", inputs: ["q"], write: false }] });
  assert.deepEqual(b, { site: "x.example", output: "ok", learned: [{ routeId: "r", what: "w", inputs: ["q"], write: false }], routeForGoal: null, note: null, owner: "done", url: null, needsOwner: true, next: ["snapshot"] });
  assert.deepEqual(toBrowseReply({ site: "x.example", output: "ok" }), { site: "x.example", output: "ok", learned: [], routeForGoal: null, note: null, owner: null, url: null, needsOwner: false, next: null });
});

test("a route failure names its route, or the network entry that failed", () => {
  assert.equal(toFailure(undefined), null);
  assert.deepEqual(toFailure({ route_id: "r1", error: "the site answered 500" }), { routeId: "r1", error: "the site answered 500" });
  assert.deepEqual(toFailure({ entry_id: "0x9", error: null }), { routeId: "0x9", error: null });
});

test("a kept option that no longer does anything is said to be ignored, once per process", async () => {
  const warnings: string[] = [];
  const listen = (w: Error & { code?: string }) => {
    if (w.code === "UNBROWSE_IGNORED_OPTION") warnings.push(w.message);
  };
  process.on("warning", listen);
  try {
    warnIgnored("aTestOption", "use the real limit");
    warnIgnored("aTestOption", "use the real limit");
    await new Promise((r) => setImmediate(r));
  } finally {
    process.off("warning", listen);
  }
  assert.deepEqual(warnings, ["unbrowse: aTestOption is ignored and not sent; use the real limit"]);
});
