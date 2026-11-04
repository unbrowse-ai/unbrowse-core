// What every framework adapter shares (unbrowse/tools): which tools `include` gives, a tool run against a client whose
// fetch records the request, and a failure turned into the answer the model reads.
import { test } from "node:test";
import assert from "node:assert/strict";
import { DEFAULT_TOOLS, TOOLS, asText, buildToolSet, buildTools, chosen, nodeOf, runTool, selectTools, toolError } from "../src/adapters/core.js";
import { UnbrowseNode } from "../src/client.js";
import { BadRequestError, UnbrowseError, errorFor } from "../src/errors.js";

type Sent = { url: string; body: unknown };

/** A client whose node answers `answer` to every request, recording each one. */
function client(answer: (s: Sent) => Response = () => Response.json({ ok: true })): { node: UnbrowseNode; sent: Sent[] } {
  const sent: Sent[] = [];
  const fetch = async (url: string | URL | Request, init: RequestInit = {}) => {
    const s = { url: String(url), body: init.body ? JSON.parse(String(init.body)) : undefined };
    sent.push(s);
    return answer(s);
  };
  return { node: new UnbrowseNode({ token: "t", baseUrl: "http://127.0.0.1:7788", session: "s1", fetch: fetch as typeof globalThis.fetch }), sent };
}

test("the default tools, or the ones include names, in its order, with or without unbrowse_", () => {
  assert.deepEqual(selectTools().map((t) => t.name), DEFAULT_TOOLS.map((n) => `unbrowse_${n}`));
  assert.deepEqual(selectTools({ include: ["unbrowse_report", "browse"] }).map((t) => t.name), ["unbrowse_report", "unbrowse_browse"]);
  assert.equal(selectTools({ include: ["do"] })[0], TOOLS.do);
  // @ts-expect-error a name there is no tool for, as a caller in plain JavaScript may pass
  assert.throws(() => selectTools({ include: ["scrape"] }), /no Unbrowse tool scrape: there are search, do, browse/);
  assert.equal(chosen, selectTools, "the earlier name is the same function");
});

test("the client is the one given, one made from the options given, or one from the environment", () => {
  const { node } = client();
  assert.equal(nodeOf(node), node);
  const made = nodeOf({ token: "t", baseUrl: "http://127.0.0.1:7801" });
  assert.ok(made instanceof UnbrowseNode);
  assert.equal(made.baseUrl, "http://127.0.0.1:7801");
  assert.ok(nodeOf() instanceof UnbrowseNode);
});

test("a tool sends the model's arguments as the node takes them: nulls dropped, inputs as strings, sessions this client's", async () => {
  const { node, sent } = client();
  assert.deepEqual(await runTool(node, TOOLS.call, { route_id: "hn-search", inputs: { q: "rust", page: 2, all: true }, fields: null }), { ok: true });
  assert.equal(sent[0]?.url, "http://127.0.0.1:7788/v1/routes/hn-search/call");
  assert.deepEqual(sent[0]?.body, { inputs: { q: "rust", page: "2", all: "true" } });
  await runTool(node, TOOLS.browse, { do: ["snapshot"] });
  assert.equal((sent[1]?.body as { session?: string }).session, "s1", "no session named: the client's own");
  await runTool(node, TOOLS.browse, { do: ["snapshot"], session: "tab2" });
  assert.equal((sent[2]?.body as { session?: string }).session, "s1:tab2", "a session the model names is one of this client's");
});

test("a tool missing an argument it needs answers so, sending nothing", async () => {
  const { node, sent } = client();
  assert.deepEqual(await runTool(node, TOOLS.call, { route_id: "" }), { error: "unbrowse_call needs route_id", code: "bad_request" });
  assert.deepEqual(await runTool(node, TOOLS.do, null), { error: "unbrowse_do needs goal", code: "bad_request" });
  assert.equal(sent.length, 0);
});

test("a failed call is the tool's answer, with the client's code for it", async () => {
  const { node } = client(() => Response.json({ error: "no such route" }, { status: 404 }));
  assert.deepEqual(await runTool(node, TOOLS.call, { route_id: "nope" }), { error: "no such route", code: "not_found" });
  assert.deepEqual(toolError(new Error("boom")), { error: "boom", code: "error" });
  assert.deepEqual(toolError("thrown text"), { error: "thrown text", code: "error" });
});

test("a node without its browser is said so, with what still works and how to get it", () => {
  const named = toolError(errorFor("this needs the node's browser", 422, "browser_missing", { install: "unbrowse browser install" }));
  assert.equal(named.code, "browser_missing");
  assert.match(named.hint ?? "", /`unbrowse browser install` on the node's machine/);
  const fetching = toolError(errorFor("this needs the node's browser", 422, "browser_missing", { browser: "installing" }));
  assert.match(fetching.hint ?? "", /fetching its browser now: try again in a minute/);
  // An older node says it only in its words, as a plain 422.
  const old = toolError(errorFor("the node has no browser: install Chrome", 422, "unprocessable"));
  assert.equal(old.code, "browser_missing");
  assert.match(old.hint ?? "", /ask the owner to install Chrome/);
  assert.equal(toolError(errorFor("the walk failed", 422, "unprocessable")).hint, undefined, "a 422 for anything else is left as it is");
});

test("each framework's tools are made from the same specs, listed or keyed by name", async () => {
  const { node, sent } = client();
  const listed = buildTools(node, { include: ["whoami", "search"] }, (spec, run) => ({ name: spec.name, run }));
  assert.deepEqual(listed.map((t) => t.name), ["unbrowse_whoami", "unbrowse_search"]);
  await listed[1]?.run({ query: "hn" });
  assert.equal(sent[0]?.url, "http://127.0.0.1:7788/v1/routes?q=hn");
  const keyed = buildToolSet(node, {}, (spec) => spec.description);
  assert.deepEqual(Object.keys(keyed), DEFAULT_TOOLS.map((n) => `unbrowse_${n}`));
  assert.match(keyed.unbrowse_do ?? "", /before you write a scraper/);
});

test("an answer as text is the text itself, else its JSON", () => {
  assert.equal(asText("plain"), "plain");
  assert.equal(asText({ a: 1 }), '{"a":1}');
  assert.equal(asText(undefined), "null");
});

test("a tool asking do to keep off the browser is refused, unsent, by a node from before the option", async () => {
  const { node, sent } = client((s) => (s.url.endsWith("/v1/whoami") ? Response.json({ agent: "a", address: "0x1", node: "old" }) : Response.json({ how: "called" })));
  const answer = (await runTool(node, TOOLS.do, { goal: "search HN stories", browser: "never" })) as { code?: string; error?: string };
  assert.equal(answer.code, "unsupported");
  assert.match(answer.error ?? "", /from before do's browser option/);
  assert.deepEqual(sent.map((s) => new URL(s.url).pathname), ["/v1/whoami"], "nothing went to do");
});

test("a tool name that is one of Object's own is no tool", () => {
  // @ts-expect-error a caller in plain JavaScript may pass any name
  assert.throws(() => selectTools({ include: ["constructor"] }), (e: unknown) => e instanceof BadRequestError && e.status === 0 && /no Unbrowse tool constructor/.test(e.message));
});

test("an answer too unlike the wire's to read is bad_response, never a TypeError", async () => {
  const { node } = client(() => Response.json({ routes: 3 }));
  await assert.rejects(node.search("x"), (e: unknown) => e instanceof UnbrowseError && e.code === "bad_response" && e.cause instanceof TypeError);
});
