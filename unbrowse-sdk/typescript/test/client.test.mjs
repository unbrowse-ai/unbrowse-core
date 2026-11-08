// A fake node answering in the shapes app/src/api.rs produces, so the client is checked against the wire format.
import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import Default, {
  Unbrowse,
  UnbrowseNode,
  UnbrowseError,
  BadRequestError,
  AuthenticationError,
  NotFoundError,
  ConflictError,
  NodeUnavailableError,
  NodeConnectionError,
  NodeTimeoutError,
  BrowserMissingError,
  UnprocessableEntityError,
} from "../dist/index.js";

// The suite sets what it needs: a developer's own UNBROWSE_* settings would change what it checks.
for (const k of Object.keys(process.env)) if (k.startsWith("UNBROWSE_")) delete process.env[k];

const TOKEN = "agent-token";
const seen = [];
let server;
let base;

const lastSite = new Map();

// What a node without its browser answers a goal that needs one (app/src/browsers.rs, `Missing::body`), at the status
// a browser that couldn't do it always had.
const MISSING = {
  error: "this needs the node's browser: the node's browser isn't installed (neither its browser program nor a Chromium). To get it, run `unbrowse browser install` on the node's machine, or set UNBROWSE_BROWSER to the browser program",
  code: "browser_missing",
  browser: "missing",
  missing: ["program", "chromium"],
  install: "unbrowse browser install",
  fetch: false,
};
// A node from before the browser was optional: whoami says nothing of the browser, and a 422 carries no code.
const OLD_TOKEN = "old-node-token";

function answer(req, body) {
  const url = new URL(req.url, "http://x");
  const old = req.headers.authorization === `Bearer ${OLD_TOKEN}`;
  if (req.headers.authorization !== `Bearer ${TOKEN}` && !old) return [401, { error: "unknown, revoked or expired agent key" }];
  const route = `${req.method} ${url.pathname}`;
  if (old) {
    if (route === "GET /v1/whoami") return [200, { agent: "claude", address: "0xabc", node: "old-mac" }];
    if (route === "POST /v1/do") return [422, { error: "the walk failed: no Chrome" }];
    return [404, { error: "no such route" }];
  }
  switch (route) {
    case "GET /v1/whoami":
      return [200, { agent: "claude", address: "0xabc", node: "lewis-mac", browser: "missing", browser_fetch: false }];
    case "GET /v1/routes":
      if (url.searchParams.get("q") === "nothing here") return [200, { routes: [] }];
      if (url.searchParams.get("q") === "flights") {
        return [200, { routes: [
          { id: "0x" + "a".repeat(64), site: "example-air.com", what: "search flights", contributor: "0xdef", fee: 0.4, remote: true, over_max: "it costs 0.4 USDC to fetch, over the owner's maximum of 0.05 USDC a fetch, and the node never pays more" },
          { id: "0x" + "b".repeat(64), site: "example-air.com", what: "search flights", contributor: "0xfed", fee: 0.02, remote: true },
        ] }];
      }
      return [200, { routes: [{ id: "hn-search", site: "hn.algolia.com", what: "search HN stories", method: "GET", path: "/api/v1/search", write: false, listed: false, yours: true, inputs: [{ name: "q", default: "rust", secret: false }] }] }];
    case "POST /v1/do": {
      // A node from before pages reads past them: "search HN stories" is answered here as such a node would.
      if (Array.isArray(body.pages) && body.goal !== "search HN stories") {
        const cut = { kept_bytes: 100, total_bytes: 900, cuts: [], whole: null, note: "cut" };
        const pages = body.pages.map((p, i) => ({ url: p.url, how: "called", ms: 40 + i, ok: true, route_id: "coin-price", data: { price: i + 1, goal: p.goal ?? body.goal, inputs: { ...body.inputs, ...p.inputs } }, ...(i === 1 && { truncated: cut }) }));
        return [200, { how: "pages", ms: 95, count: { called: pages.length }, pages, fields: { "coin-price": [{ path: "volume", kind: "number", example: "12" }] }, pending: [] }];
      }
      if (!body.goal) return [400, { error: "say what you want in goal, e.g. 'search Hacker News stories'" }];
      const hn = { id: "hn-search", site: "hn.algolia.com", what: "search HN stories", method: "GET", path: "/api/v1/search", write: false, listed: false, yours: true, inputs: [{ name: "q", default: "rust", secret: false }] };
      const call = { ok: true, ms: 212, data: { hits: [{ title: body.inputs.q ?? "rust" }] }, error: null, paid_unb: null, possible_commit: false, retry: "as_is" };
      if (body.goal === "search HN stories") return [200, { how: "called", route: hn, result: call }];
      if (body.goal === "search HN comments") return [200, { how: "learned", picked_by: "judge", route: { ...hn, id: "hn-comments", what: body.goal }, result: call, route_failed: { route_id: "old-comments", error: "the site answered 404" } }];
      if (body.goal === "search flights") {
        const entry = { id: "0x" + "b".repeat(64), contributor: "0xfed", fee: 0.02, listed_as: { site: "example-air.com", what: "Search flights" } };
        return [200, { how: "network", entry, result: { ...call, paid_usdc: 0.02, paid_unb: 0.02, network: { entry_id: entry.id, cached: false } } }];
      }
      if (body.goal === "an empty answer") return [200, null];
      if (body.goal === "a new way") return [200, { how: "teleported", result: call }];
      if (body.goal === "search hotels") {
        const skipped = { entries: [{ entry_id: "0x" + "c".repeat(64), fee_usdc: 0.4 }], max_fetch_usdc: 0.05, why: "1 route other contributors list for this site do this, but the cheapest costs 0.4 USDC to fetch, over the owner's maximum of 0.05 USDC a fetch" };
        return [200, { how: "browse", site: "hotels.example", page: "- searchbox [ref=e1]", why: "no call on the page answers the goal", network_skipped: skipped }];
      }
      if (body.goal === "find python libraries") {
        const offers = { entries: [{ entry_id: "0x" + "d".repeat(64), what: "search PyPI packages", fee_usdc: 0.01 }], next: "If one does what you asked, call it with unbrowse_call and its entry_id" };
        return [200, { how: "learned", picked_by: "the rule", route: { ...hn, id: "pypi", what: body.goal }, result: call, network_offers: offers }];
      }
      if (body.goal === "search stories") return [409, { error: "routes on hn.algolia.com, news.example do that: give url, a page of the site you mean" }];
      // No route does it, so the page is walked: a node without its browser says so, and so does one told never.
      if (body.goal === "list new arrivals") {
        if (body.browser === "never") return [422, { ...MISSING, error: "this needs the node's browser, and the call said browser: never. Call a route that does it (unbrowse_search), or let the call use the browser", browser: "missing" }];
        return [422, MISSING];
      }
      if (!body.url) return [404, { error: "no route does that yet: give url, a page that does it, and the node learns it" }];
      return [200, { how: "browse", site: "chat.example.com", page: '- textbox "Message" [ref=e3]', why: "no call on the page answers the goal", next: "drive it with unbrowse_browse" }];
    }
    case "POST /v1/routes/hn-search/call":
      return [200, { ok: true, ms: 212, data: { hits: [{ title: body.inputs.q }] }, error: null, paid_unb: null, possible_commit: false, retry: "as_is" }];
    case "POST /v1/routes/list-rows/call": {
      const truncated = { kept_bytes: 65400, total_bytes: 2900000, cuts: [{ at: "/items", kept: 70, total: 3000, unit: "items" }], whole: "/home/me/.unbrowse/answers/1-list-rows.json", note: "The answer is 2832 KB, over the 64 KB a reply carries" };
      const fields = { returned: ["items[].id"], more: [{ path: "items[].title", kind: "long text", example: "x…" }], more_total: 1, whole: false, add: "call again with fields" };
      return [200, { ok: true, ms: 90, data: { items: [] }, error: null, paid_usdc: null, possible_commit: false, retry: "as_is", truncated, fields }];
    }
    case "POST /v1/routes/post-listing/call":
      return [200, { ok: false, ms: 900, data: null, error: "the site answered 502", paid_unb: null, possible_commit: true, retry: "check_first" }];
    case "POST /v1/routes/paused/call":
      return [503, { error: "the node is paused by its owner" }];
    case "GET /v1/open":
      return [200, { link: "unbrowse://example.com", site: "example.com", routes: [{ id: "0xe", remote: true, contributor: "0xc", fee: 0.5, listed_as: { site: "example.com", what: "flights" }, link: "unbrowse://example.com/0xe" }], unavailable: "no chain", next: "Nothing was called or paid." }];
    case "GET /v1/logins":
      return [200, {
        logins: [{ ref: "vault:example.com:me", site: "example.com" }],
        cards: [{ label: "visa", last4: "4242", number: "vault:card:visa:number", expiry: "vault:card:visa:expiry", month: "vault:card:visa:month",
          year: "vault:card:visa:year", yy: "vault:card:visa:yy", cvv: "vault:card:visa:cvv", name: "vault:card:visa:name" }],
      }];
    case "POST /v1/report":
      if (!body.kind || !body.summary) return [400, { error: "unbrowse_report needs kind" }];
      return [200, {
        report: "queued", why: "the relay didn't answer (offline?); the node keeps it and sends it later", fingerprint: "1392a3941a151c5e",
        scrubbed: { query: 1 }, contents: { kind: body.kind, summary: body.summary, url: "https://github.com/superdesigndev/treg", source: "agent" },
      }];
    case "POST /v1/routes/hn-search/judge": {
      if (!["right", "wrong"].includes(body.verdict)) return [400, { error: "verdict is right or wrong" }];
      if (body.intent || body.bounty) {
        const answered = { route_id: "hn-search", intent_id: body.intent ?? null, bounty: body.bounty ?? null, report: body.report ?? null, does: body.verdict === "right" };
        return [200, { answered, next: "Reported for the bounty." }];
      }
      const hn = { id: "hn-search", site: "hn.algolia.com", what: body.what ?? "search HN stories", method: "GET", path: "/api/v1/search", write: false, listed: false, yours: true, inputs: [{ name: "q", default: "rust", secret: false }] };
      const wrong_pages = body.verdict === "wrong" && body.url ? [{ page: "https://hn.algolia.com/?q=x", why: body.why }] : [];
      return [200, { route: hn, judged: { wrong_pages, named: !!body.what, fields: body.fields ?? [] }, next: "unbrowse_do with your goal and this url now passes the route over" }];
    }
    case "POST /v1/browse": {
      const [verb, arg] = body.do;
      if (body.session === "no-browser") return [422, MISSING];
      // Like the node, a command naming no site acts on the site its own session browsed last.
      const site = verb === "open" ? new URL(arg).hostname : body.site || lastSite.get(body.session) || "last.example";
      lastSite.set(body.session, site);
      const reply = { site, output: `${verb} done` };
      if (verb === "click") {
        reply.learned = [{ route_id: "send-message", what: "send a message", inputs: ["text"], write: true }];
        reply.note = "A route does this now";
      }
      if (verb === "ask_owner") {
        Object.assign(reply, { output: "The owner did it on the page and gave it back.", owner: "done", url: "https://chat.example.com/inbox", waited_s: 300, note: "The page is yours again" });
      }
      if (verb === "open" && body.goal === "send a message") {
        reply.route_for_goal = { route_id: "send-message", what: "send a message", inputs: ["text"], write: true };
      }
      return [200, reply];
    }
  }
  return [404, { error: "no such route: search, or say what you want with unbrowse_do" }];
}

before(async () => {
  server = http.createServer((req, res) => {
    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      const body = raw ? JSON.parse(raw) : undefined;
      seen.push({ method: req.method, url: req.url, headers: req.headers, body });
      const [status, json] = answer(req, body);
      res.writeHead(status, { "content-type": "application/json" });
      res.end(JSON.stringify(json));
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  base = `http://127.0.0.1:${server.address().port}`;
});

// Idle keep-alive connections would hold the server open past the last test.
after(() => {
  server.closeAllConnections();
  server.close();
});

const node = () => new UnbrowseNode({ token: TOKEN, baseUrl: base + "/" });
const last = () => seen[seen.length - 1];

test("reads the token and address from the environment", async () => {
  process.env.UNBROWSE_NODE = base;
  process.env.UNBROWSE_AGENT_TOKEN = TOKEN;
  try {
    const who = await new UnbrowseNode().whoami();
    assert.deepEqual(who, { agent: "claude", address: "0xabc", node: "lewis-mac", browser: "missing", browserFetch: false });
    assert.equal(last().headers.authorization, `Bearer ${TOKEN}`);
  } finally {
    delete process.env.UNBROWSE_NODE;
    delete process.env.UNBROWSE_AGENT_TOKEN;
  }
});

test("search encodes the query and marks local routes as not remote", async () => {
  const routes = await node().search("hn stories & more");
  assert.equal(last().url, "/v1/routes?q=hn%20stories%20%26%20more");
  assert.equal(routes[0].id, "hn-search");
  assert.equal(routes[0].remote, false);
  assert.deepEqual(routes[0].inputs, [{ name: "q", default: "rust", secret: false }]);
});

test("search returns network routes with their fee, and says which are over the owner's maximum", async () => {
  const [over, under] = await node().search("flights");
  assert.equal(over.remote, true);
  assert.equal(over.fee, 0.4);
  assert.equal(over.contributor, "0xdef");
  assert.match(over.overMax, /maximum of 0\.05 USDC/);
  assert.equal(under.overMax, undefined);
  assert.deepEqual(await node().search("nothing here"), []);
});

test("do calls the route that does the goal, sending nothing about payment", async () => {
  // An older caller's paysUsd still compiles and is dropped: the node pays a route's fee itself.
  const n = node();
  const r = await n.do("search HN stories", { url: "https://hn.algolia.com/?q=rust", inputs: { q: "tauri", page: 2 }, paysUsd: 3 });
  assert.deepEqual(last().body, { goal: "search HN stories", url: "https://hn.algolia.com/?q=rust", inputs: { q: "tauri", page: "2" }, session: n.session });
  assert.equal(r.how, "called");
  assert.equal(r.route.id, "hn-search");
  assert.deepEqual(r.result, { ok: true, ms: 212, data: { hits: [{ title: "tauri" }] }, truncated: null, error: null, paidUsdc: null, paidUnb: null, possibleCommit: false, retry: "as_is", remote: false, fields: null });
  assert.equal(r.pickedBy, null);
  assert.equal(r.routeFailed, null);
  assert.equal(r.networkSkipped, null);
});

test("do answers with another contributor's route the node paid for itself", async () => {
  const r = await node().do("search flights", { url: "https://example-air.com/?from=SIN" });
  assert.equal(r.how, "network");
  assert.deepEqual(r.entry, { id: "0x" + "b".repeat(64), contributor: "0xfed", fee: 0.02, listedAs: { site: "example-air.com", what: "Search flights" } });
  assert.equal(r.result.ok, true);
  assert.equal(r.result.paidUsdc, 0.02);
  assert.equal(r.result.paidUnb, 0.02, "the old name still reads the same amount");
});

test("do offers the site's routes listed in other words", async () => {
  const r = await node().do("find python libraries", { url: "https://pypi.org/search/?q=numpy" });
  assert.equal(r.how, "learned");
  assert.deepEqual(r.networkOffers.entries, [{ entryId: "0x" + "d".repeat(64), what: "search PyPI packages", feeUsdc: 0.01 }]);
  assert.match(r.networkOffers.next, /unbrowse_call/);
  const none = await node().do("search hotels", { url: "https://hotels.example/" });
  assert.equal(none.networkOffers, null);
});

test("do says which routes it passed over for costing more than the owner's maximum", async () => {
  const r = await node().do("search hotels", { url: "https://hotels.example/" });
  assert.equal(r.how, "browse");
  assert.deepEqual(r.networkSkipped.entries, [{ entryId: "0x" + "c".repeat(64), feeUsdc: 0.4 }]);
  assert.equal(r.networkSkipped.maxFetchUsdc, 0.05);
  assert.match(r.networkSkipped.why, /over the owner's maximum/);
});

test("do says when it learned the route, and which route failed first", async () => {
  const r = await node().do("search HN comments", { url: "https://hn.algolia.com/?q=rust&type=comment" });
  assert.equal(r.how, "learned");
  assert.equal(r.pickedBy, "judge");
  assert.equal(r.route.id, "hn-comments");
  assert.deepEqual(r.routeFailed, { routeId: "old-comments", error: "the site answered 404" });
});

test("do hands over the page when it needs hands", async () => {
  const r = await node().do("send a message", { url: "https://chat.example.com/" });
  assert.equal(r.how, "browse");
  assert.equal(r.site, "chat.example.com");
  assert.match(r.page, /ref=e3/);
  assert.equal(r.why, "no call on the page answers the goal");
});

test("do without a url or a route, or with routes on two sites, throws", async () => {
  await assert.rejects(node().do("send a message"), (e) => e.code === "not_found" && /give url/.test(e.message));
  await assert.rejects(node().do("search stories"), (e) => e.code === "conflict");
});

test("call sends inputs as strings, and nothing about payment", async () => {
  const r = await node().call("hn-search", { q: "tauri", page: 2, tags: true }, { paysUsd: 12.5 });
  assert.deepEqual(last().body, { inputs: { q: "tauri", page: "2", tags: "true" } });
  assert.deepEqual(r, { ok: true, ms: 212, data: { hits: [{ title: "tauri" }] }, truncated: null, error: null, paidUsdc: null, paidUnb: null, possibleCommit: false, retry: "as_is", remote: false, fields: null });
});

test("a call whose answer was cut down says where, how much, and where the whole of it is", async () => {
  const r = await node().call("list-rows");
  assert.deepEqual(r.truncated, {
    keptBytes: 65400, totalBytes: 2900000, cuts: [{ at: "/items", kept: 70, total: 3000, unit: "items" }],
    whole: "/home/me/.unbrowse/answers/1-list-rows.json", note: "The answer is 2832 KB, over the 64 KB a reply carries",
  });
});

test("a call says which fields it handed back and lists the rest, and asks for more by path", async () => {
  const r = await node().call("list-rows", {}, { fields: ["items[].title"] });
  assert.deepEqual(last().body, { inputs: {}, fields: ["items[].title"] });
  assert.deepEqual(r.fields, { returned: ["items[].id"], more: [{ path: "items[].title", kind: "long text", example: "x…" }], moreTotal: 1, whole: false });
});

test("a call that does not pass resolves with what to do next", async () => {
  const r = await node().call("post-listing", {}, { pays: true });
  assert.deepEqual(last().body, { inputs: {} });
  assert.equal(r.ok, false);
  assert.equal(r.possibleCommit, true);
  assert.equal(r.retry, "check_first");
});

test("refusals throw UnbrowseError with the node's reason and a code from the status", async () => {
  await assert.rejects(node().call("paused"), (e) => e instanceof UnbrowseError && e.status === 503 && e.code === "unavailable" && e.message === "the node is paused by its owner");
  await assert.rejects(node().call("nope"), (e) => e.code === "not_found");
  await assert.rejects(new UnbrowseNode({ token: "wrong", baseUrl: base }).whoami(), (e) => e.code === "unauthorized");
  await assert.rejects(node().do(""), (e) => e.code === "bad_request");
});

test("each refusal is its own UnbrowseError subclass, named for itself", async () => {
  const is = (Cls, code) => (e) => e instanceof Cls && e instanceof UnbrowseError && e.name === Cls.name && e.code === code;
  await assert.rejects(node().call("paused"), is(NodeUnavailableError, "unavailable"));
  await assert.rejects(node().call("nope"), is(NotFoundError, "not_found"));
  await assert.rejects(new UnbrowseNode({ token: "wrong", baseUrl: base }).whoami(), is(AuthenticationError, "unauthorized"));
  await assert.rejects(new UnbrowseNode({ baseUrl: base }).whoami(), is(AuthenticationError, "unauthorized"));
  await assert.rejects(node().do(""), is(BadRequestError, "bad_request"));
  await assert.rejects(node().do("search stories"), is(ConflictError, "conflict"));
});

test("Unbrowse is UnbrowseNode under the familiar name, and the default export", () => {
  assert.equal(Unbrowse, UnbrowseNode);
  assert.equal(Default, UnbrowseNode);
  assert.ok(new Unbrowse({ token: TOKEN, baseUrl: base }) instanceof UnbrowseNode);
});

test("no token fails before reaching the node", async () => {
  const before = seen.length;
  await assert.rejects(new UnbrowseNode({ baseUrl: base }).whoami(), (e) => e.code === "unauthorized" && /UNBROWSE_AGENT_TOKEN/.test(e.message));
  assert.equal(seen.length, before);
});

test("a node that isn't running is unreachable, not a crash", async () => {
  const closed = http.createServer();
  await new Promise((r) => closed.listen(0, "127.0.0.1", r));
  const port = closed.address().port;
  await new Promise((r) => closed.close(r));
  await assert.rejects(new UnbrowseNode({ token: TOKEN, baseUrl: `http://127.0.0.1:${port}` }).whoami(), (e) => e instanceof NodeConnectionError && !(e instanceof NodeTimeoutError) && e.code === "unreachable" && e.status === 0);
});

test("a node too slow to answer times out", async () => {
  const slow = http.createServer(() => {});
  await new Promise((r) => slow.listen(0, "127.0.0.1", r));
  try {
    const n = new UnbrowseNode({ token: TOKEN, baseUrl: `http://127.0.0.1:${slow.address().port}`, timeoutMs: 100 });
    await assert.rejects(n.whoami(), (e) => e instanceof NodeTimeoutError && e instanceof NodeConnectionError && e.code === "timeout");
  } finally {
    slow.closeAllConnections();
    slow.close();
  }
});

test("opening a link shows what it names and calls nothing", async () => {
  const p = await node().open("unbrowse://example.com");
  assert.equal(last().url, "/v1/open?q=unbrowse%3A%2F%2Fexample.com");
  assert.equal(p.site, "example.com");
  assert.equal(p.unavailable, "no chain");
  assert.equal(p.routes[0].link, "unbrowse://example.com/0xe");
  assert.equal(p.routes[0].listedAs.what, "flights");
});

test("logins are references only", async () => {
  assert.deepEqual(await node().logins(), [{ ref: "vault:example.com:me", site: "example.com" }]);
});

test("whoami says whether the node has its browser; capabilities reads it, and an older node's as unknown", async () => {
  assert.deepEqual(await node().whoami(), { agent: "claude", address: "0xabc", node: "lewis-mac", browser: "missing", browserFetch: false });
  assert.deepEqual(await node().capabilities(), { browser: "missing", fetchesBrowser: false, browserOption: true });
  const old = new UnbrowseNode({ token: OLD_TOKEN, baseUrl: base });
  assert.deepEqual(await old.whoami(), { agent: "claude", address: "0xabc", node: "old-mac" });
  assert.deepEqual(await old.capabilities(), { browser: "unknown", fetchesBrowser: false, browserOption: false });
});

test("a goal that needs the browser the node lacks throws BrowserMissingError, saying what and how", async () => {
  await assert.rejects(node().do("list new arrivals", { url: "https://shop.example/new" }), (e) => {
    assert.ok(e instanceof BrowserMissingError && e instanceof UnprocessableEntityError && e instanceof UnbrowseError);
    assert.equal(e.name, "BrowserMissingError");
    assert.equal(e.code, "browser_missing");
    assert.equal(e.status, 422);
    assert.equal(e.browser, "missing");
    assert.deepEqual(e.missing, ["program", "chromium"]);
    assert.equal(e.install, "unbrowse browser install");
    assert.equal(e.fetches, false);
    assert.match(e.message, /unbrowse browser install/);
    return true;
  });
  assert.equal(last().body.browser, undefined, "auto, the default, isn't sent");
  // An older node's 422 names no code: it stays the browser's UnprocessableEntityError it always was.
  await assert.rejects(new UnbrowseNode({ token: OLD_TOKEN, baseUrl: base }).do("list new arrivals", { url: "https://shop.example/new" }), (e) => e instanceof UnprocessableEntityError && !(e instanceof BrowserMissingError) && e.code === "unprocessable");
});

test("do can keep a call off the browser, and won't ask that of a node that can't keep it", async () => {
  const r = await node().do("search HN stories", { browser: "never" });
  assert.equal(r.how, "called");
  assert.equal(last().body.browser, "never");
  await node().do("search HN stories", { browser: "if_present" });
  assert.equal(last().body.browser, "if_present");
  await assert.rejects(node().do("list new arrivals", { url: "https://shop.example/new", browser: "never" }), (e) => e instanceof BrowserMissingError && /browser: never/.test(e.message));
  const before = seen.length;
  await assert.rejects(new UnbrowseNode({ token: OLD_TOKEN, baseUrl: base }).do("search HN stories", { browser: "never" }), (e) => e.code === "unsupported" && /from before/.test(e.message));
  assert.ok(!seen.slice(before).some((r) => r.url.startsWith("/v1/do")), "nothing was sent to the old node's do");
});

test("the browser's methods throw BrowserMissingError on a node without it", async () => {
  const b = node().browser({ session: "no-browser" });
  await assert.rejects(b.open("https://shop.example/"), (e) => e instanceof BrowserMissingError && e.install === "unbrowse browser install");
  await assert.rejects(b.snapshot(), BrowserMissingError);
});

test("a browser asks the owner for what only they can do, and hears how it went", async () => {
  const b = node().browser({ site: "chat.example.com" });
  const r = await b.askOwner("sign in to the chat", { timeoutS: 600 });
  assert.deepEqual(last().body, { do: ["ask_owner", "sign in to the chat", "--timeout", "600"], site: "chat.example.com", goal: "", session: b.session });
  assert.equal(r.owner, "done");
  assert.equal(r.url, "https://chat.example.com/inbox");
  await b.askOwner("pass the check");
  assert.deepEqual(last().body.do, ["ask_owner", "pass the check"]);
  assert.equal((await b.snapshot()).owner, null, "only an ask says how the owner answered");
});

test("a browser keeps to its site and goal, and gathers what it learned", async () => {
  const b = node().browser({ goal: "send a message" });
  const opened = await b.open("https://chat.example.com/inbox");
  assert.deepEqual(last().body, { do: ["open", "https://chat.example.com/inbox"], site: "", goal: "send a message", session: b.session });
  assert.equal(b.site, "chat.example.com");
  assert.equal(opened.routeForGoal.routeId, "send-message");
  assert.equal(b.routeForGoal.routeId, "send-message");

  await b.snapshot({ interactive: true, depth: 3, selector: "#main" });
  assert.deepEqual(last().body, { do: ["snapshot", "-i", "-d", "3", "-s", "#main"], site: "chat.example.com", goal: "send a message", session: b.session });

  await b.fill("@e4", "hello there");
  const clicked = await b.click("@e5");
  await b.click("@e5");
  assert.equal(clicked.learned[0].routeId, "send-message");
  assert.equal(clicked.note, "A route does this now");
  assert.equal(b.learned.length, 1, "a route learned twice is listed once");

  await b.wait({ text: "Sent", timeoutMs: 5000 });
  assert.deepEqual(last().body.do, ["wait", "--text", "Sent", "--timeout", "5000"]);
  await b.wait(500);
  assert.deepEqual(last().body.do, ["wait", "500"]);
  await b.find("role", "button", "click", undefined, { name: "Send", exact: true });
  assert.deepEqual(last().body.do, ["find", "role", "button", "click", "--name", "Send", "--exact"]);
  await b.find("label", "Email", "fill", "me@example.com");
  assert.deepEqual(last().body.do, ["find", "label", "Email", "fill", "me@example.com"]);
  await b.scroll("down", 400);
  assert.deepEqual(last().body.do, ["scroll", "down", "400"]);
  await b.attr("@e2", "href");
  assert.deepEqual(last().body.do, ["get", "attr", "@e2", "href"]);

  await b.close();
  assert.deepEqual(last().body.do, ["close"]);
});

test("each client browses in its own session, so two agents on one site each drive their own page", async () => {
  const [a, b] = [node(), node()];
  assert.ok(a.session && b.session && a.session !== b.session, "a session drawn fresh per client");
  await a.browser().open("https://shop.example/a");
  await b.browser().open("https://news.example/b");
  assert.equal((await a.browse(["get", "url"])).site, "shop.example", "a's next command acts on a's page");
  assert.equal(last().body.session, a.session);
  await a.do("search HN stories");
  assert.equal(last().body.session, a.session, "a page do opens is the client's session's too");
  const named = new UnbrowseNode({ token: TOKEN, baseUrl: base, session: "checkout" });
  assert.equal(named.session, "checkout");
  await named.browser({ session: "other" }).snapshot();
  assert.equal(last().body.session, "other", "a browser can name its own");
});

test("eval gives a long script its time", async () => {
  const b = node().browser({ site: "shop.example" });
  await b.eval("document.title");
  assert.deepEqual(last().body.do, ["eval", "document.title"]);
  await b.eval("await slow()", { timeoutMs: 120000 });
  assert.deepEqual(last().body.do, ["eval", "--timeout", "120000", "await slow()"]);
});

test("the MCP server config points at /mcp with the token", () => {
  assert.deepEqual(node().mcpServer(), { type: "http", url: `${base}/mcp`, headers: { Authorization: `Bearer ${TOKEN}` } });
});

test("cards come from the vault as references, never numbers", async () => {
  const cards = await new UnbrowseNode({ token: TOKEN, baseUrl: base }).cards();
  assert.equal(last().url, "/v1/logins");
  assert.deepEqual(cards.map((c) => [c.label, c.last4, c.number, c.cvv]), [["visa", "4242", "vault:card:visa:number", "vault:card:visa:cvv"]]);
});

test("a report goes in the API's names and comes back saying it was scrubbed and queued", async () => {
  const r = await node().report({ kind: "wrong_data", summary: "returned another repo", expected: "treg", got: "firecrawl", routeId: "r1", url: "https://github.com/superdesigndev/treg?tab=1" });
  assert.deepEqual(last().body, { kind: "wrong_data", summary: "returned another repo", expected: "treg", got: "firecrawl", route_id: "r1", url: "https://github.com/superdesigndev/treg?tab=1" });
  assert.equal(last().url, "/v1/report");
  assert.equal(r.report, "queued");
  assert.equal(r.issue, null);
  assert.equal(r.newIssue, false);
  assert.deepEqual(r.scrubbed, { query: 1 });
  assert.equal(r.contents.url, "https://github.com/superdesigndev/treg");
});

test("a judgment goes in the API's names and says what the route now holds", async () => {
  const r = await node().judge({ routeId: "hn-search", verdict: "wrong", url: "https://hn.algolia.com/?q=x#top", why: "no stories", what: "", fields: [] });
  assert.equal(last().url, "/v1/routes/hn-search/judge");
  // Empty optional fields aren't sent, as the node would read them as given; the route's id rides in the path.
  assert.deepEqual(last().body, { verdict: "wrong", url: "https://hn.algolia.com/?q=x#top", why: "no stories" });
  assert.deepEqual(r.wrongPages, [{ page: "https://hn.algolia.com/?q=x", why: "no stories" }]);
  assert.equal(r.route.id, "hn-search");
  const kept = await node().judge({ routeId: "hn-search", verdict: "right", what: "search HN stories by date", fields: ["hits[].title"] });
  assert.deepEqual([kept.named, kept.fields, kept.route.what], [true, ["hits[].title"], "search HN stories by date"]);
});

// The node writes agent-api.json from its one list of primitives. Every primitive's SDK methods must exist and reach its
// route: a primitive added to the node fails this until the SDK has it, and says how to call it here.
test("every primitive the node has is reachable from the SDK", async () => {
  const { readFileSync } = await import("node:fs");
  const manifest = JSON.parse(readFileSync(new URL("../../../unbrowse-node/agent-api.json", import.meta.url), "utf8"));
  const node = new UnbrowseNode({ token: TOKEN, baseUrl: base });
  // How to call each SDK method once; browser() opens nothing until it's used, so it's reached through browse().
  const calls = {
    search: () => node.search("x"),
    open: () => node.open("unbrowse://example.com"),
    do: () => node.do("search HN stories", { url: "https://hn.algolia.com/?q=x" }),
    browse: () => node.browse(["snapshot"]),
    browser: () => node.browser().snapshot(),
    logins: () => node.logins(),
    cards: () => node.cards(),
    call: () => node.call("hn-search", { q: "x" }),
    whoami: () => node.whoami(),
    candidates: () => node.candidates(),
    verify: () => node.verify("0x01", "0x02", 1),
    report: () => node.report({ kind: "wrong_data", summary: "x", expected: "x", got: "y" }),
    judge: () => node.judge({ routeId: "hn-search", verdict: "right" }),
  };
  for (const p of manifest.primitives) {
    for (const m of p.sdk) {
      assert.equal(typeof node[m], "function", `the SDK has no ${m}() for ${p.tool}`);
      assert.ok(calls[m], `add how to call ${m}() to this test (${p.tool})`);
      const before = seen.length;
      await calls[m]().catch(() => {});
      const want = p.path.replace("{id}", "hn-search");
      assert.ok(seen.slice(before).some((r) => r.method === p.method && new URL(r.url, "http://x").pathname === want), `${m}() reaches ${p.method} ${want}`);
    }
  }
});

test("doPages asks for many pages in one call and answers each in the client's names", async () => {
  const r = await node().doPages("get a coin's price", ["https://coins.example/btc", { url: "https://coins.example/eth", goal: "get ether's price", inputs: { days: 7 } }], { inputs: { currency: "usd" }, fields: ["volume"] });
  assert.equal(last().url, "/v1/do");
  assert.deepEqual(last().body.pages, [{ url: "https://coins.example/btc" }, { url: "https://coins.example/eth", goal: "get ether's price", inputs: { days: "7" } }]);
  assert.deepEqual([last().body.inputs, last().body.fields, typeof last().body.session], [{ currency: "usd" }, ["volume"], "string"]);
  assert.equal(last().body.url, undefined, "pages go in place of url");
  assert.deepEqual(r.pages.map((p) => [p.url, p.routeId, p.data.price]), [["https://coins.example/btc", "coin-price", 1], ["https://coins.example/eth", "coin-price", 2]]);
  assert.deepEqual(r.pages[1].data.inputs, { currency: "usd", days: "7" });
  assert.deepEqual(r.fields, { "coin-price": [{ path: "volume", kind: "number", example: "12" }] });
  assert.deepEqual([r.ms, r.pending, r.pages[0].error, r.pages[0].routeFailed, r.pages[0].truncated], [95, [], null, null, null]);
  assert.deepEqual([r.pages[1].truncated.keptBytes, r.pages[1].truncated.totalBytes], [100, 900]);
});

test("doPages refuses a node that answers one page as do does", async () => {
  await assert.rejects(node().doPages("search HN stories", ["https://hn.algolia.com/?q=x"]), (e) => e.code === "unsupported" && /from before do's pages/.test(e.message));
});

test("a bounty is answered in the node's own record, and a judgment is never read as one", async () => {
  const a = await node().answerBounty({ routeId: "hn-search", verdict: "right", intent: "0x0i" });
  assert.deepEqual(last().body, { verdict: "right", intent: "0x0i" });
  assert.deepEqual(a.answered, { route_id: "hn-search", intent_id: "0x0i", bounty: null, report: null, does: true });
  const r = await node().answerBounty({ routeId: "hn-search", verdict: "wrong", bounty: 4, report: 9 });
  assert.deepEqual([r.answered.bounty, r.answered.report, r.answered.does], [4, 9, false]);
  await assert.rejects(node().answerBounty({ routeId: "hn-search", verdict: "right" }), (e) => e.code === "unsupported");
});

test("setting baseUrl sends the next request there", async () => {
  const n = new UnbrowseNode({ token: TOKEN, baseUrl: "http://127.0.0.1:9" });
  n.baseUrl = base + "/";
  assert.equal(n.baseUrl, base);
  assert.equal((await n.whoami()).node, "lewis-mac");
  assert.equal(n.mcpServer().url, `${base}/mcp`);
});

test("a framework tool keeps a call off the browser only where the node can keep it", async () => {
  const { runTool, TOOLS } = await import("../dist/adapters/core.js");
  const before = seen.length;
  const old = new UnbrowseNode({ token: OLD_TOKEN, baseUrl: base });
  const r = await runTool(old, TOOLS.do, { goal: "search HN stories", browser: "never" });
  assert.equal(r.code, "unsupported");
  assert.ok(!seen.slice(before).some((x) => x.url.startsWith("/v1/do")), "nothing was sent to the old node's do");
  const ok = await runTool(node(), TOOLS.do, { goal: "search HN stories", inputs: { q: "rust" }, browser: "never" });
  assert.equal(ok.how, "called");
  assert.equal(last().body.browser, "never");
});

test("one message says a token is missing, wherever it's found missing", async () => {
  const n = new UnbrowseNode({ baseUrl: base });
  const said = [];
  await n.whoami().catch((e) => said.push(e.message));
  try {
    n.mcpServer();
  } catch (e) {
    said.push(e.message);
  }
  assert.equal(said.length, 2);
  assert.equal(said[0], said[1]);
  assert.match(said[0], /Unbrowse app, Wallet, New agent key/);
});

test("an answer that isn't JSON is said where it arrives, not as a TypeError later", async () => {
  const page = http.createServer((req, res) => {
    res.writeHead(200, { "content-type": "text/html" });
    res.end("<html>a captive portal</html>");
  });
  await new Promise((r) => page.listen(0, "127.0.0.1", r));
  try {
    const n = new UnbrowseNode({ token: TOKEN, baseUrl: `http://127.0.0.1:${page.address().port}` });
    await assert.rejects(n.do("search HN stories"), (e) => e instanceof UnbrowseError && e.code === "unsupported" && e.status === 200 && /isn't JSON/.test(e.message) && /captive/.test(e.body));
  } finally {
    page.closeAllConnections();
    page.close();
  }
});

test("an empty answer to a primitive is refused, not read as an empty list", async () => {
  // The fake writes the JSON null, which reads as nothing, as an empty body does.
  await assert.rejects(node().do("an empty answer"), (e) => e.code === "unsupported" && /with nothing/.test(e.message));
});

test("an answer that breaks part way is said as one that never came", async () => {
  const broken = http.createServer((req, res) => {
    res.writeHead(200, { "content-type": "application/json", "content-length": "1000" });
    res.write('{"agent": "cl');
    setTimeout(() => res.socket.destroy(), 20);
  });
  await new Promise((r) => broken.listen(0, "127.0.0.1", r));
  try {
    const n = new UnbrowseNode({ token: TOKEN, baseUrl: `http://127.0.0.1:${broken.address().port}` });
    await assert.rejects(n.whoami(), (e) => e instanceof NodeConnectionError && e.code === "unreachable");
  } finally {
    broken.closeAllConnections();
    broken.close();
  }
});

test("a page that needs hands says what to do next", async () => {
  const r = await node().do("send a chat message", { url: "https://chat.example.com" });
  assert.equal(r.how, "browse");
  assert.equal(r.next, "drive it with unbrowse_browse");
});

test("an empty UNBROWSE_NODE counts as unset", () => {
  process.env.UNBROWSE_NODE = "";
  try {
    assert.equal(new UnbrowseNode({ token: TOKEN }).baseUrl, "http://127.0.0.1:7788");
  } finally {
    delete process.env.UNBROWSE_NODE;
  }
});

test("a do answer this client doesn't know is said as such, never read as a call", async () => {
  await assert.rejects(node().do("a new way"), (e) => e.code === "unsupported" && /teleported/.test(e.message));
});
