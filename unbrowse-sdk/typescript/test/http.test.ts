// The transport every client sends through, against a fetch that answers what each test says: what goes out, how an
// answer reads, and how each way a request fails is named.
import { test } from "node:test";
import assert from "node:assert/strict";
import { DEFAULT_NODE, DEFAULT_TIMEOUT_MS, authHeader, env, resetCleartextWarnings, retarget, send, sendForBlob, sendRaw, tokenOf, transportFor, type Transport } from "../src/http.js";
import { BrowserMissingError, NodeConnectionError, NodeTimeoutError, NotFoundError, UnbrowseError } from "../src/errors.js";

type Sent = { url: string; init: RequestInit };

/** A transport whose fetch records what it was asked and answers `answer`. */
function fake(answer: (sent: Sent) => Response | Promise<Response>, over: Partial<Transport> = {}): { t: Transport; sent: Sent[] } {
  const sent: Sent[] = [];
  const fetch = async (url: string | URL | Request, init: RequestInit = {}) => {
    const s = { url: String(url), init };
    sent.push(s);
    return answer(s);
  };
  return { t: { baseUrl: "http://127.0.0.1:7788", token: "t0k", timeoutMs: 1000, fetch: fetch as typeof globalThis.fetch, ...over }, sent };
}

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const headersOf = (s: Sent) => s.init.headers as Record<string, string>;

/** The error a promise fails with, for asserting on it field by field. */
async function failure(p: Promise<unknown>): Promise<UnbrowseError> {
  try {
    await p;
  } catch (e) {
    assert.ok(e instanceof UnbrowseError, `an UnbrowseError, not ${String(e)}`);
    return e;
  }
  assert.fail("it didn't fail");
}

test("a request carries the token, its JSON body and what it accepts", async () => {
  const { t, sent } = fake(() => json(200, { ok: true }));
  assert.deepEqual(await send(t, "POST", "/v1/do", { body: { goal: "x" }, accept: "application/json" }), { ok: true });
  assert.equal(sent[0]?.url, "http://127.0.0.1:7788/v1/do");
  assert.equal(sent[0]?.init.method, "POST");
  assert.equal(sent[0]?.init.body, JSON.stringify({ goal: "x" }));
  assert.deepEqual(headersOf(sent[0]!), { authorization: "Bearer t0k", "content-type": "application/json", accept: "application/json" });
});

test("without a body or a token, neither is sent", async () => {
  const { t, sent } = fake(() => json(200, {}), { token: undefined });
  await send(t, "GET", "/v1/whoami");
  assert.deepEqual(headersOf(sent[0]!), {});
  assert.equal(sent[0]?.init.body, undefined);
});

test("an answer that isn't JSON fails as bad_response, an empty one too", async () => {
  const empty = await failure(send(fake(() => new Response("", { status: 200 })).t, "POST", "/owner/hands_stop"));
  assert.deepEqual([empty.code, empty.status, empty.message], ["bad_response", 200, "the node answered something that isn't JSON: nothing"]);
  assert.equal(await send(fake(() => json(200, null)).t, "POST", "/owner/hands_stop"), null, "JSON null is an answer");
  const e = await failure(send(fake(() => new Response("<html>a proxy's page</html>", { status: 200 })).t, "GET", "/v1/whoami"));
  assert.equal(e.code, "bad_response");
  assert.equal(e.status, 200);
  assert.equal(e.body, "<html>a proxy's page</html>");
  assert.match(e.message, /isn't JSON: <html>/);
});

test("a refusal is the class its status names, with the node's reason", async () => {
  const e = await failure(send(fake(() => json(404, { error: "no such route" })).t, "GET", "/v1/routes/x"));
  assert.ok(e instanceof NotFoundError);
  assert.deepEqual([e.code, e.status, e.message, e.name], ["not_found", 404, "no such route", "NotFoundError"]);
  assert.deepEqual(e.body, { error: "no such route" });
});

test("a code the node names says more than its status", async () => {
  const e = await failure(send(fake(() => json(422, { error: "needs the browser", code: "browser_missing", install: "unbrowse browser install" })).t, "POST", "/v1/do"));
  assert.ok(e instanceof BrowserMissingError);
  assert.equal(e.install, "unbrowse browser install");
  const other = await failure(send(fake(() => json(422, { error: "the walk failed", code: "something_new" })).t, "POST", "/v1/do"));
  assert.equal(other.code, "unprocessable", "a code with no class here reads as the status's");
});

test("a status with no name here is http_<status>, and 502 is bad_gateway", async () => {
  assert.equal((await failure(send(fake(() => json(418, { error: "teapot" })).t, "GET", "/x"))).code, "http_418");
  const gw = await failure(send(fake(() => new Response("upstream down", { status: 502, statusText: "Bad Gateway" })).t, "GET", "/x"));
  assert.deepEqual([gw.code, gw.message, gw.body], ["bad_gateway", "upstream down", "upstream down"]);
  const bare = await failure(send(fake(() => new Response("", { status: 503, statusText: "Service Unavailable" })).t, "GET", "/x"));
  assert.deepEqual([bare.code, bare.message], ["unavailable", "Service Unavailable"], "no body: the status text is the reason");
});

test("nothing at the address is unreachable, and no answer in time is a timeout", async () => {
  const down = await failure(send(fake(() => Promise.reject(new TypeError("fetch failed"))).t, "GET", "/v1/whoami"));
  assert.ok(down instanceof NodeConnectionError && !(down instanceof NodeTimeoutError));
  assert.deepEqual([down.code, down.status], ["unreachable", 0]);
  assert.match(down.message, /couldn't reach the node at http:\/\/127\.0\.0\.1:7788.*fetch failed/);
  assert.ok(down.cause instanceof TypeError, "the failed fetch is the error's cause");
  const page = await failure(send(fake(() => Promise.reject(new TypeError("fetch failed")), { baseUrl: "" }).t, "GET", "/owner/x"));
  assert.match(page.message, /this page's origin/);

  const hang = (s: Sent) => new Promise<Response>((_, reject) => s.init.signal?.addEventListener("abort", () => reject(s.init.signal?.reason)));
  const slow = await failure(send(fake(hang, { timeoutMs: 20 }).t, "GET", "/v1/whoami"));
  assert.ok(slow instanceof NodeTimeoutError && slow instanceof NodeConnectionError);
  assert.match(slow.message, /within 20 ms/);
});

test("a request the caller aborts fails with the caller's own reason", async () => {
  const hang = (s: Sent) => new Promise<Response>((_, reject) => s.init.signal?.addEventListener("abort", () => reject(s.init.signal?.reason)));
  const stop = new AbortController();
  const p = send(fake(hang).t, "GET", "/v1/whoami", { signal: stop.signal });
  stop.abort(new Error("the caller stopped"));
  await assert.rejects(p, /the caller stopped/);
});

test("timeoutMs 0 waits as long as the caller's signal lets it", async () => {
  const { t, sent } = fake(() => json(200, {}), { timeoutMs: 0 });
  await send(t, "GET", "/owner/events");
  assert.equal(sent[0]?.init.signal, undefined, "no timer at all");
});

test("a raw request hands back the response, and fails as any other", async () => {
  const res = await sendRaw(fake(() => new Response(new Uint8Array([0xff, 0xd8]), { status: 200 })).t, "GET", "/owner/frame?walk=");
  assert.deepEqual([...new Uint8Array(await res.arrayBuffer())], [0xff, 0xd8]);
  const e = await failure(sendRaw(fake(() => json(404, { error: "no picture of that walk" })).t, "GET", "/owner/frame?walk=none"));
  assert.ok(e instanceof NotFoundError);
});

test("a transport takes its options, else the environment, else the defaults", () => {
  const was = { node: process.env.UNBROWSE_NODE, token: process.env.UNBROWSE_AGENT_TOKEN };
  try {
    delete process.env.UNBROWSE_NODE;
    delete process.env.UNBROWSE_AGENT_TOKEN;
    const d = transportFor({}, "UNBROWSE_AGENT_TOKEN");
    assert.deepEqual([d.baseUrl, d.token, d.timeoutMs], [DEFAULT_NODE, undefined, DEFAULT_TIMEOUT_MS]);
    process.env.UNBROWSE_NODE = "http://127.0.0.1:7801/";
    process.env.UNBROWSE_AGENT_TOKEN = "from-env";
    const e = transportFor({}, "UNBROWSE_AGENT_TOKEN");
    assert.deepEqual([e.baseUrl, e.token], ["http://127.0.0.1:7801", "from-env"], "the address loses its trailing slash");
    const o = transportFor({ baseUrl: "http://localhost:9//", token: "given", timeoutMs: 5 }, "UNBROWSE_AGENT_TOKEN");
    assert.deepEqual([o.baseUrl, o.token, o.timeoutMs], ["http://localhost:9", "given", 5]);
  } finally {
    for (const [k, v] of [["UNBROWSE_NODE", was.node], ["UNBROWSE_AGENT_TOKEN", was.token]] as const) {
      if (v === undefined) delete process.env[k];
      else process.env[k] = v;
    }
  }
});

test("a token bound for another machine over plain http is warned of once per host, and still sent", () => {
  const warnings: string[] = [];
  const listen = (w: Error & { code?: string }) => {
    if (w.code === "UNBROWSE_CLEARTEXT_TOKEN") warnings.push(w.message);
  };
  process.on("warning", listen);
  return new Promise<void>((done) => {
    transportFor({ baseUrl: "http://10.1.2.3:7788", token: "t" }, "X");
    transportFor({ baseUrl: "http://10.1.2.3:7788/", token: "t" }, "X");
    transportFor({ baseUrl: "http://127.0.0.1:7788", token: "t" }, "X");
    transportFor({ baseUrl: "http://localhost:7788", token: "t" }, "X");
    transportFor({ baseUrl: "http://[::1]:7788", token: "t" }, "X");
    transportFor({ baseUrl: "https://node.example", token: "t" }, "X");
    transportFor({ baseUrl: "http://10.9.9.9:7788" }, "X");
    // Warnings are emitted on the next tick.
    setImmediate(() => {
      process.off("warning", listen);
      assert.equal(warnings.length, 1, warnings.join("\n"));
      assert.match(warnings[0] ?? "", /10\.1\.2\.3:7788 over http/);
      done();
    });
  });
});

test("an environment variable set but empty reads as unset", () => {
  const was = process.env.UNBROWSE_NODE;
  try {
    process.env.UNBROWSE_NODE = "";
    assert.equal(env("UNBROWSE_NODE"), undefined);
    assert.equal(transportFor({}, "X").baseUrl, DEFAULT_NODE, "an empty UNBROWSE_NODE isn't the page's origin");
    assert.equal(transportFor({ baseUrl: "" }, "X").baseUrl, "", "only baseUrl: \"\" asks for the page's origin");
  } finally {
    if (was === undefined) delete process.env.UNBROWSE_NODE;
    else process.env.UNBROWSE_NODE = was;
  }
});

test("a token can be read for each request, and retargeting keeps it unless given another", async () => {
  let current = "first";
  const { t, sent } = fake(() => json(200, {}), { token: () => current });
  await send(t, "GET", "/owner/node_info");
  current = "second";
  await send(t, "GET", "/owner/node_info");
  assert.deepEqual(sent.map((s) => headersOf(s).authorization), ["Bearer first", "Bearer second"]);
  const moved = retarget(t, "http://127.0.0.1:7801/");
  assert.deepEqual([moved.baseUrl, tokenOf(moved)], ["http://127.0.0.1:7801", "second"]);
  assert.equal(tokenOf(retarget(t, "http://127.0.0.1:7801", "own")), "own");
});

test("retargeting a token to another machine over http warns as a new transport does", () => {
  const warnings: string[] = [];
  const listen = (w: Error & { code?: string }) => {
    if (w.code === "UNBROWSE_CLEARTEXT_TOKEN") warnings.push(w.message);
  };
  process.on("warning", listen);
  return new Promise<void>((done) => {
    const local = transportFor({ baseUrl: "http://127.0.0.1:7788" }, "X");
    retarget(local, "http://10.7.7.7:7788", "found-token");
    setImmediate(() => {
      process.off("warning", listen);
      assert.equal(warnings.length, 1);
      assert.match(warnings[0] ?? "", /10\.7\.7\.7/);
      done();
    });
  });
});

test("a body that stops coming fails as a timeout, as a request that never answered does", async () => {
  const stalled = (s: Sent) => {
    const body = new ReadableStream<Uint8Array>({
      start(c) {
        c.enqueue(new TextEncoder().encode('{"partial":'));
        s.init.signal?.addEventListener("abort", () => c.error(s.init.signal?.reason));
      },
    });
    return new Response(body, { status: 200 });
  };
  const e = await failure(send(fake(stalled, { timeoutMs: 30 }).t, "GET", "/v1/whoami"));
  assert.ok(e instanceof NodeTimeoutError, `a timeout, not ${e.name}`);
  const blob = await failure(sendForBlob(fake(stalled, { timeoutMs: 30 }).t, "GET", "/owner/frame?walk="));
  assert.ok(blob instanceof NodeTimeoutError);
});

test("the authorization a request carries is the token as a Bearer", () => {
  assert.equal(authHeader({ ...fake(() => json(200, {})).t, token: "abc" }), "Bearer abc");
  assert.equal(authHeader({ ...fake(() => json(200, {})).t, token: undefined }), undefined);
  assert.equal(authHeader({ ...fake(() => json(200, {})).t, token: () => "fresh" }), "Bearer fresh");
});

test("a host is warned of again once the warnings are reset", () => {
  const warnings: string[] = [];
  const listen = (w: Error & { code?: string }) => {
    if (w.code === "UNBROWSE_CLEARTEXT_TOKEN") warnings.push(w.message);
  };
  process.on("warning", listen);
  return new Promise<void>((done) => {
    transportFor({ baseUrl: "http://10.1.2.3:7788", token: "t" }, "X");
    resetCleartextWarnings();
    transportFor({ baseUrl: "http://10.1.2.3:7788", token: "t" }, "X");
    setImmediate(() => {
      process.off("warning", listen);
      assert.equal(warnings.length, 1, "warned before this test, and once again after the reset");
      done();
    });
  });
});
