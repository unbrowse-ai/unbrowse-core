// The node's wire records read into the package's own shapes, one converter at a time: today's records as
// agent-api.json types them (each fixture `satisfies` its wire type, so a stale one fails to compile), and an older
// node's, missing what it didn't send yet.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fieldsArg, omitEmpty, reportTool, inputStrings, toBrowseReply, toCallResult, toDoResult, toFailure, toPagesResult, toRoute, toWhoami } from "../src/convert.js";
import type * as W from "../src/generated.js";
import type { PrimitiveResult } from "../src/generated.js";
import { paidUsdc } from "../src/legacy.js";
import type { CallResult, DoResult, Route } from "../src/types.js";
import { UnbrowseError } from "../src/errors.js";

const REPUTATION = { default: true, unverified: false, counted_uses: 12, pass_rate: 0.9, unavailable: false, version: 3 } satisfies W.Reputation;
const LOCAL = { id: "hn-search", site: "hn.algolia.com", what: "search HN stories", method: "GET", path: "/api/v1/search", write: false, listed: true, yours: true, inputs: [{ name: "q", default: "rust", secret: false }] } satisfies W.Route;
const REMOTE = { id: "0xabc", remote: true, contributor: "0xdef", fee: 0.02, listed_as: { site: "air.example", what: "search flights" }, unverified: "listed, not checked", over_max: "over the owner's maximum", reputation: REPUTATION } satisfies W.Route;
const CALL = { ok: true, ms: 212, data: { hits: [] }, error: null, paid_usdc: 0.02, paid_unb: 0.02, possible_commit: false, retry: "as_is", truncated: null } satisfies W.CallResult;

/** An older node's record: what today's wire type requires, it may not have sent. */
const older = <T>(r: object) => r as T;

test("a local route reads as the node describes it", () => {
  const expected: Route = { id: "hn-search", site: "hn.algolia.com", what: "search HN stories", remote: false, method: "GET", path: "/api/v1/search", write: false, listed: true, yours: true, inputs: [{ name: "q", default: "rust", secret: false }] };
  assert.deepEqual(toRoute(LOCAL), expected);
});

test("another node's route keeps its lister's words apart from the keys its own routes use", () => {
  const r = toRoute(REMOTE);
  assert.deepEqual([r.id, r.site, r.what, r.remote], ["0xabc", "", "", true], "never under site and what");
  assert.deepEqual(r.listedAs, { site: "air.example", what: "search flights" });
  assert.deepEqual([r.contributor, r.fee, r.overMax], ["0xdef", 0.02, "over the owner's maximum"]);
  assert.deepEqual(r.reputation, { default: true, unverified: false, countedUses: 12, passRate: 0.9, unavailable: false, version: 3 });
});

test("a call reads as the client's CallResult", () => {
  const expected: CallResult = { ok: true, ms: 212, data: { hits: [] }, truncated: null, error: null, paidUsdc: 0.02, paidUnb: 0.02, possibleCommit: false, retry: "as_is", remote: false, fields: null };
  assert.deepEqual(toCallResult(CALL), expected);
  const fields = toCallResult({ ...CALL, fields: { returned: ["a"], more: [{ path: "b", kind: "text" }, { path: "c", kind: "long text", example: "x…" }], more_total: 2, whole: false } });
  assert.deepEqual(fields.fields, { returned: ["a"], more: [{ path: "b", kind: "text" }, { path: "c", kind: "long text", example: "x…" }], moreTotal: 2, whole: false });
});

test("an older node's call reads with what it lacks filled in", () => {
  const r = toCallResult(older<W.CallResult>({ ok: "yes", data: undefined, paid_unb: 0.5 }));
  assert.deepEqual([r.ok, r.ms, r.data, r.error, r.retry, r.possibleCommit, r.truncated, r.fields], [false, 0, null, null, null, false, null, null]);
  assert.deepEqual([r.paidUsdc, r.paidUnb], [0.5, 0.5], "paid_unb alone is the amount, in USDC");
  const cut = toCallResult({ ...CALL, truncated: { kept_bytes: 10, total_bytes: 99, cuts: [{ at: "/items", kept: 2, total: 9, unit: "items" }], whole: null, note: "cut" } });
  assert.deepEqual(cut.truncated, { keptBytes: 10, totalBytes: 99, cuts: [{ at: "/items", kept: 2, total: 9, unit: "items" }], whole: null, note: "cut" });
});

test("what a call paid is paid_usdc, else the paid_unb an older node sends instead", () => {
  assert.equal(paidUsdc({ paid_usdc: 0.1, paid_unb: 9 }), 0.1);
  assert.equal(paidUsdc({ paid_usdc: null, paid_unb: 0.3 }), 0.3);
  assert.equal(paidUsdc({ paid_unb: 0 }), 0);
  assert.equal(paidUsdc({}), null);
});

type DoWire = PrimitiveResult<"unbrowse_do">;

test("do's answer reads by how it went, each with what came beside it", () => {
  const called = toDoResult(older<DoWire>({ how: "called", route: LOCAL, result: CALL, picked_by: "judge", route_failed: { entry_id: "0x1", error: null }, network_offers: { entries: [{ entry_id: "0x2", what: "x", fee_usdc: 0.01 }], next: "call it" } }));
  assert.equal(called.how, "called");
  assert.deepEqual([called.route.id, called.pickedBy], ["hn-search", "judge"]);
  assert.deepEqual(called.routeFailed, { routeId: "0x1", error: null }, "a network entry that failed is named by its entry");
  assert.deepEqual(called.networkOffers, { entries: [{ entryId: "0x2", what: "x", feeUsdc: 0.01 }], next: "call it" });
  assert.deepEqual([called.networkSkipped, called.paymentRefused], [null, null]);

  const learned = toDoResult(older<DoWire>({ how: "learned", route: LOCAL, result: CALL, payment_refused: { entry_id: "0x3", error: "over the daily limit", why: "raise it" } }));
  assert.equal(learned.how, "learned");
  assert.deepEqual(learned.paymentRefused, { entryId: "0x3", error: "over the daily limit", why: "raise it" });

  const browse = toDoResult(older<DoWire>({ how: "browse", site: "chat.example", page: "- textbox", network_skipped: { entries: [{ entry_id: "0x4", fee_usdc: 0.4 }], max_fetch_usdc: 0.05, why: "too dear" } }));
  const expected: DoResult = { how: "browse", site: "chat.example", page: "- textbox", why: "", routeFailed: null, networkSkipped: { entries: [{ entryId: "0x4", feeUsdc: 0.4 }], maxFetchUsdc: 0.05, why: "too dear" }, networkOffers: null, paymentRefused: null };
  assert.deepEqual(browse, expected);

  const network = toDoResult(older<DoWire>({ how: "network", entry: { id: "0x5", contributor: "0xdef", fee: 0.02, listed_as: { site: "air.example", what: "flights" }, reputation: REPUTATION }, result: CALL, explored: true }));
  assert.equal(network.how, "network");
  assert.deepEqual(network.entry, { id: "0x5", contributor: "0xdef", fee: 0.02, listedAs: { site: "air.example", what: "flights" }, reputation: toRoute(REMOTE).reputation });
  assert.equal(network.explored, true);
  const unexplored = toDoResult(older<DoWire>({ how: "network", result: CALL }));
  assert.ok(unexplored.how === "network" && !("explored" in unexplored));
  assert.deepEqual(unexplored.entry, { id: "", contributor: "", fee: 0, listedAs: { site: "", what: "" } }, "an older node names no entry");
});

test("one url is never answered as several pages, nor several as one", () => {
  // Both come after the node answered, so neither carries the status 0 of a request never sent.
  assert.throws(() => toDoResult(older<DoWire>({ how: "pages", pages: [] })), (e: unknown) => e instanceof UnbrowseError && e.code === "bad_response" && e.status === 200);
  assert.throws(() => toPagesResult(older<DoWire>({ how: "called", route: LOCAL, result: CALL })), (e: unknown) => e instanceof UnbrowseError && e.code === "unsupported" && e.status === 200 && /from before do's pages/.test(e.message));
});

test("several pages read each as its own answer, with the fields their routes can add", () => {
  const r = toPagesResult(
    older<DoWire>({
      how: "pages",
      ms: 900,
      count: { called: 1, browse: 1 },
      pages: [
        { url: "https://a.example/1", how: "called", ms: 300, ok: true, route_id: "r1", data: { n: 1 } },
        { url: "https://a.example/2", how: "browse", ms: 600, ok: false, why: "needs a click", route_failed: { route_id: "r0", error: "404" } },
      ],
      fields: { r1: [{ path: "items[].title", kind: "text", example: "x" }] },
    }),
  );
  assert.deepEqual(r.pages, [
    { url: "https://a.example/1", how: "called", ms: 300, ok: true, routeId: "r1", data: { n: 1 }, error: null, why: null, routeFailed: null },
    { url: "https://a.example/2", how: "browse", ms: 600, ok: false, routeId: null, data: null, error: null, why: "needs a click", routeFailed: { routeId: "r0", error: "404" } },
  ]);
  assert.deepEqual(r.fields, { r1: [{ path: "items[].title", kind: "text", example: "x" }] });
  assert.deepEqual([r.ms, r.count, r.pending], [900, { called: 1, browse: 1 }, []]);
});

test("whoami and a browse reply read what the node sent, and an older node's without what it didn't", () => {
  assert.deepEqual(toWhoami({ agent: "a", address: "0x1", node: "n", browser: "present", browser_fetch: true }), { agent: "a", address: "0x1", node: "n", browser: "present", fetchesBrowser: true, browserFetch: true });
  assert.deepEqual(toWhoami(older<PrimitiveResult<"unbrowse_whoami">>({ agent: "a", address: "0x1", node: "n" })), { agent: "a", address: "0x1", node: "n" });
  const b = toBrowseReply(older<PrimitiveResult<"unbrowse_browse">>({ site: "x.example", output: "ok", owner: "elsewhere", next: ["snapshot", 3], needs_owner: true }));
  assert.deepEqual(b, { site: "x.example", output: "ok", learned: [], routeForGoal: null, note: null, owner: null, url: null, needsOwner: true, next: ["snapshot"] });
});

test("a route failure, inputs and an empty optional text read as the node takes them", () => {
  assert.equal(toFailure(undefined), null);
  assert.deepEqual(toFailure({ route_id: "r1", error: "the site answered 500" }), { routeId: "r1", error: "the site answered 500" });
  assert.deepEqual(inputStrings({ q: "rust", page: 2, all: false }), { q: "rust", page: "2", all: "false" });
  assert.deepEqual([omitEmpty(""), omitEmpty(undefined), omitEmpty("x")], [undefined, undefined, "x"]);
  assert.deepEqual([fieldsArg(undefined), fieldsArg([]), fieldsArg(["a"])], [undefined, undefined, ["a"]]);
});

test("a report names its tool as the node takes it, with or without unbrowse_", () => {
  assert.equal(reportTool("do"), "unbrowse_do");
  assert.equal(reportTool("unbrowse_call"), "unbrowse_call");
  assert.equal(reportTool(undefined), undefined);
  assert.equal(reportTool("scrape"), "scrape", "a name this client doesn't know is the node's to take or refuse");
});
