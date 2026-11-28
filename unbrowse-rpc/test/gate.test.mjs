import { test } from "node:test";
import assert from "node:assert/strict";
import { secp256k1 } from "@noble/curves/secp256k1";
import { keccak_256 } from "@noble/hashes/sha3";
import * as gate from "../src/gate.js";
import { passMessage, signerOf, readPass, refusal, privyUser, MAX_PASS_AHEAD_S } from "../src/gate.js";

// Foundry's first test account, a public key pair, and a pass it signed with `cast wallet sign` (standard EIP-191).
const TEST_KEY = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
const TEST_ADDR = "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266";
const CAST_SIG = "0x7652984c75850825d098c6ff1118a1a7c454471324c79080c9dadfcbc4215380174dc4bc14bb8f5f98ad4a8319e1ade90166d4762cc98fa7ab6bf5ae54248a661b";

const hex = (b) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
function sign(message, key = TEST_KEY) {
  const body = new TextEncoder().encode(message);
  const all = new Uint8Array([...new TextEncoder().encode(`\x19Ethereum Signed Message:\n${body.length}`), ...body]);
  const s = secp256k1.sign(keccak_256(all), key);
  return "0x" + hex(s.toCompactRawBytes()) + (27 + s.recovery).toString(16);
}

test("a pass signed by standard EIP-191 tooling is read as its node's", () => {
  assert.equal(signerOf(passMessage("arc-testnet", 1900000000), CAST_SIG), TEST_ADDR);
  const p = readPass("arc-testnet", `${TEST_ADDR}.1900000000.${CAST_SIG}`, 1900000000 - 3600);
  assert.deepEqual(p, { node: TEST_ADDR });
});

test("a pass is good only for its network, its node and its day", () => {
  const now = 1_800_000_000;
  const exp = now + 86_400;
  const sig = sign(passMessage("arc-mainnet", exp));
  assert.equal(readPass("arc-mainnet", `${TEST_ADDR}.${exp}.${sig}`, now).node, TEST_ADDR);
  assert.match(readPass("arc-testnet", `${TEST_ADDR}.${exp}.${sig}`, now).why, /isn't signed by the node/, "another network");
  assert.match(readPass("arc-mainnet", `0x${"11".repeat(20)}.${exp}.${sig}`, now).why, /isn't signed by the node/, "another node named");
  assert.match(readPass("arc-mainnet", `${TEST_ADDR}.${exp}.${sig}`, exp).why, /ran out/, "expired");
  const far = now + MAX_PASS_AHEAD_S + 60;
  assert.match(readPass("arc-mainnet", `${TEST_ADDR}.${far}.${sign(passMessage("arc-mainnet", far))}`, now).why, /too far ahead/);
  assert.match(readPass("arc-mainnet", "nonsense", now).why, /a pass is/);
});

test("only the methods a node calls are relayed, and logs only over a node's window", () => {
  assert.equal(refusal({ method: "eth_call", params: [] }), null);
  assert.equal(refusal({ method: "eth_sendRawTransaction", params: ["0x00"] }), null);
  assert.match(refusal({ method: "debug_traceTransaction", params: [] }), /isn't relayed/);
  assert.match(refusal({ method: "eth_newBlockFilter", params: [] }), /isn't relayed/);
  assert.equal(refusal({ method: "eth_getLogs", params: [{ fromBlock: "0x1", toBlock: "0x2710" }] }), null, "10,000 blocks");
  assert.match(refusal({ method: "eth_getLogs", params: [{ fromBlock: "0x1", toBlock: "0x2711" }] }), /at most/, "10,001 blocks");
  assert.match(refusal({ method: "eth_getLogs", params: [{ fromBlock: "latest", toBlock: "latest" }] }), /numbered/);
  assert.equal(refusal({ method: "eth_getLogs", params: [{ blockHash: "0x" + "ab".repeat(32) }] }), null, "one block by hash");
});

// ---- Privy access tokens ----

const b64url = (bytes) => Buffer.from(bytes).toString("base64").replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
async function privyKey(kid) {
  const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"]);
  const pub = await crypto.subtle.exportKey("jwk", pair.publicKey);
  return { pair, jwk: { kty: "EC", crv: "P-256", x: pub.x, y: pub.y, kid, alg: "ES256", use: "sig" } };
}
async function token(pair, kid, claims) {
  const head = b64url(Buffer.from(JSON.stringify({ alg: "ES256", typ: "JWT", kid })));
  const body = b64url(Buffer.from(JSON.stringify(claims)));
  const sig = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, pair.privateKey, new TextEncoder().encode(`${head}.${body}`));
  return `${head}.${body}.${b64url(new Uint8Array(sig))}`;
}

test("a Privy access token names its user only when Privy signed it for this app and it hasn't run out", async () => {
  const now = 1_800_000_000;
  const app = "app-under-test";
  const { pair, jwk } = await privyKey("k1");
  const other = await privyKey("k1");
  const jwks = { keys: [jwk] };
  const good = { iss: "privy.io", aud: app, sub: "did:privy:abc", exp: now + 3600, iat: now };
  assert.deepEqual(await privyUser(await token(pair, "k1", good), jwks, app, now), { user: "did:privy:abc" });
  assert.match((await privyUser(await token(other.pair, "k1", good), jwks, app, now)).why, /signature/, "signed by a key Privy didn't publish");
  assert.match((await privyUser(await token(pair, "k1", { ...good, aud: "another-app" }), jwks, app, now)).why, /another Privy app/);
  assert.match((await privyUser(await token(pair, "k1", { ...good, iss: "elsewhere" }), jwks, app, now)).why, /not issued by Privy/);
  assert.match((await privyUser(await token(pair, "k1", { ...good, exp: now - 1 }), jwks, app, now)).why, /ran out/);
  assert.match((await privyUser(await token(pair, "k9", good), { keys: [jwk, (await privyKey("k2")).jwk] }, app, now)).why, /doesn't publish/);
  assert.match((await privyUser("a.b", jwks, app, now)).why, /not a token/);
});

// A node refused a moment before its owner signed in is served at once: a refusal is kept for seconds, a membership
// for minutes (seen 2026-11-18 on the production gateway, where a refusal was kept 5 minutes).
test("a refusal is kept for seconds, a membership for minutes", async () => {
  const { cachedMember, MEMBER_TTL_MS, NOT_MEMBER_TTL_MS } = await import("../src/gate.js");
  assert.ok(NOT_MEMBER_TTL_MS <= 15_000, "a refusal is asked again within seconds");
  assert.equal(cachedMember(undefined, 0), undefined);
  assert.equal(cachedMember({ at: 0, yes: false }, NOT_MEMBER_TTL_MS - 1), false);
  assert.equal(cachedMember({ at: 0, yes: false }, NOT_MEMBER_TTL_MS), undefined, "past it: the member list is asked again");
  assert.equal(cachedMember({ at: 0, yes: false }, 60_000), undefined, "a minute later the refusal is long gone");
  assert.equal(cachedMember({ at: 0, yes: true }, 60_000), true, "a member is still a member a minute later");
  assert.equal(cachedMember({ at: 0, yes: true }, MEMBER_TTL_MS), undefined);
});

test("a batch costs one unit of the rate limit per call", async () => {
  const spent = [];
  const limiter = (room) => ({ limit: async ({ key }) => (spent.push(key), { success: spent.length <= room }) });
  assert.equal(typeof gate.withinRate, "function");
  const calls = Array.from({ length: gate.MAX_BATCH }, (_, i) => ({ id: i }));
  assert.equal(await gate.withinRate(limiter(600), "0xnode", calls), true);
  assert.equal(spent.length, gate.MAX_BATCH, "one unit a call, not one a request");
  assert.deepEqual([...new Set(spent)], ["0xnode"]);
  spent.length = 0;
  assert.equal(await gate.withinRate(limiter(49), "0xnode", calls), false, "a batch the limit can't cover is refused");
  spent.length = 0;
  assert.equal(await gate.withinRate(limiter(5), "0xnode", [{ id: 1 }]), true, "a single call costs one");
});

test("a node's decision-model request runs as it is, on the Clef the gateway serves, which the answer names", () => {
  const ask = { model: "clef", state: { goal: "search videos", exchanges: [{ index: 2, method: "POST", path: "/api/v1/search" }] }, questions: { goal: { type: "choice", instructions: "Which?", criteria: { 1: "a", 2: "b" } }, p2: { type: "noul", instructions: "Is #2 it?" } } };
  assert.deepEqual(gate.clefInput(ask, "clef-flash"), { model: "@cf/cloudflare/clef-flash", input: { ...ask, model: "clef-flash" } });
  assert.equal(gate.clefInput(ask).model, "@cf/cloudflare/clef-flash", "no model configured: the fast one");
  assert.equal(gate.clefInput({ ...ask, model: " clef-flash " }, "clef").model, "@cf/cloudflare/clef", "a gateway that serves clef runs clef");
  assert.equal(gate.clefInput({ state: ask.state, questions: ask.questions }, "clef-flash").input.model, "clef-flash", "no model named");
  assert.equal(gate.clefInput(ask, "not-a-model").model, "@cf/cloudflare/clef-flash", "a config naming no Clef serves the fast one");
});

test("a request Clef can't take is refused before it runs, saying why", () => {
  const q = { q: { type: "noul", instructions: "Is it?" } };
  assert.match(gate.clefInput(null).why, /System One request/);
  assert.match(gate.clefInput([]).why, /System One request/);
  assert.match(gate.clefInput({ model: "gpt", state: "s", questions: q }).why, /no model gpt/);
  assert.match(gate.clefInput({ model: "clef", questions: q }).why, /no state/);
  assert.match(gate.clefInput({ model: "clef", state: "s", questions: [] }).why, /map of id/);
  assert.match(gate.clefInput({ model: "clef", state: "s", questions: {} }).why, /1 to 64/);
  const many = Object.fromEntries(Array.from({ length: gate.MAX_CLEF_QUESTIONS + 1 }, (_, i) => [`q${i}`, q.q]));
  assert.match(gate.clefInput({ model: "clef", state: "s", questions: many }).why, /1 to 64/);
  assert.match(gate.clefInput({ model: "clef", state: "s", questions: { q: { type: "essay", instructions: "Write" } } }).why, /question q is noul, choice or score/);
});

test("a pass for Clef is its own: a chain's pass doesn't open it, nor Clef's a chain", () => {
  const now = 1_800_000_000;
  const exp = now + 86_400;
  const forClef = `${TEST_ADDR}.${exp}.${sign(passMessage(gate.CLEF_SCOPE, exp))}`;
  const forChain = `${TEST_ADDR}.${exp}.${sign(passMessage("arc-mainnet", exp))}`;
  assert.deepEqual(readPass(gate.CLEF_SCOPE, forClef, now), { node: TEST_ADDR });
  assert.match(readPass(gate.CLEF_SCOPE, forChain, now).why, /isn't signed by the node/);
  assert.match(readPass("arc-mainnet", forClef, now).why, /isn't signed by the node/);
});

// A body that yields `chunks` pieces of `size` bytes, counting how many were read.
function counted(chunks, size, headers = {}) {
  const read = { pieces: 0, cancelled: false };
  const piece = new Uint8Array(size).fill(0x61);
  const body = new ReadableStream({
    pull(c) {
      if (read.pieces === chunks) return c.close();
      read.pieces += 1;
      c.enqueue(piece);
    },
    cancel() {
      read.cancelled = true;
    },
  });
  return { request: new Request("https://gw.example/clef/p/v1/systemone", { method: "POST", body, headers, duplex: "half" }), read };
}

test("a body is held to its cap in bytes, not in characters", async () => {
  const max = 1024;
  const wide = "é".repeat(max / 2 + 1); // 513 characters, 1,026 bytes
  assert.ok(wide.length <= max && new TextEncoder().encode(wide).length > max);
  const post = (text) => new Request("https://gw.example/x", { method: "POST", body: text });
  assert.equal((await gate.readBounded(post(wide), max)).tooBig, true, "over the cap in bytes");
  assert.deepEqual(await gate.readBounded(post("é".repeat(max / 2)), max), { text: "é".repeat(max / 2) }, "at the cap, read whole");
  assert.deepEqual(await gate.readBounded(post(""), max), { text: "" });
});

test("a body over its cap is refused without being read whole, however it is sent", async () => {
  const max = 4 * 1024;
  const streamed = counted(16 * 1024, 1024); // 16 MiB, no length said
  assert.equal((await gate.readBounded(streamed.request, max)).tooBig, true);
  assert.ok(streamed.read.pieces <= max / 1024 + 2, `read no more than the cap and a piece: ${streamed.read.pieces} pieces`);
  assert.ok(streamed.read.cancelled, "the rest is never pulled");
  // A length said over the cap is refused before a byte is read.
  const said = counted(16 * 1024, 1024);
  const declared = { headers: new Headers({ "content-length": String(16 * 1024 * 1024) }), body: said.request.body };
  assert.equal((await gate.readBounded(declared, max)).tooBig, true);
  assert.equal(said.read.pieces, 0, "nothing read");
  const within = counted(3, 1024);
  assert.deepEqual(await gate.readBounded(within.request, max), { text: "a".repeat(3 * 1024) });
});

test("every body the Worker reads is read within its cap", async () => {
  const { readFileSync } = await import("node:fs");
  const worker = readFileSync(new URL("../src/worker.js", import.meta.url), "utf8");
  assert.doesNotMatch(worker, /request\.(text|json|arrayBuffer|formData|blob)\(/, "a body read with no cap: read it with gate.js readBounded");
  assert.doesNotMatch(worker, /request\.body\b/, "a body read by hand: read it with gate.js readBounded");
  for (const handler of ["join", "relay", "decide", "solve"]) {
    const at = worker.indexOf(`function ${handler}(`);
    const body = worker.slice(at, worker.indexOf("\n}\n", at));
    assert.match(body, /readBounded\(request, MAX_[A-Z_]+\)/, `${handler} reads its body within a cap`);
  }
});

// Names every plain object answers to without holding them.
const INHERITED = ["constructor", "__proto__", "toString", "hasOwnProperty", "valueOf", "isPrototypeOf"];

test("a name every object inherits is no model and no network", () => {
  const ask = { state: "s", questions: { q: { type: "noul", instructions: "Is it?" } } };
  for (const name of INHERITED) {
    assert.match(String(gate.clefInput({ ...ask, model: name }).why), /no model/, `a request naming ${name}`);
    assert.equal(gate.clefInput({ ...ask, model: "clef" }, name).model, "@cf/cloudflare/clef-flash", `a config naming ${name} serves the fast one`);
    assert.equal(gate.clefInput(ask, name).model, "@cf/cloudflare/clef-flash", `and to a request naming no model too (${name})`);
    assert.equal(gate.NETWORKS.get?.(name), undefined, `no network ${name}`);
  }
  assert.equal(gate.NETWORKS.get("arc-testnet").chainId, 5042002);
  assert.deepEqual([...gate.NETWORKS.keys()], ["arc-mainnet", "arc-testnet"]);
});

// The gateway's own source, its comments and its strings left out: what it runs.
async function sourceCode() {
  const { readFileSync, readdirSync } = await import("node:fs");
  const dir = new URL("../src/", import.meta.url);
  const token = /\/\*[\s\S]*?\*\/|\/\/[^\n]*|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|`(?:\\.|[^`\\])*`/g;
  return readdirSync(dir).filter((f) => f.endsWith(".js")).map((f) => [f, readFileSync(new URL(f, dir), "utf8").replace(token, (t) => (t.startsWith("/") ? " " : '""'))]);
}

test("every allowlist and lookup the gateway makes is a Map, a Set or its own keys", async () => {
  for (const [file, code] of await sourceCode()) {
    for (const [what, pattern] of [
      ["an `in` test, which finds what an object inherits", /\bin\b/],
      ["a table kept as a plain object: keep it as a Map or a Set", /\b(?:const|let|var)\s+[A-Z][A-Z0-9_]*\s*=\s*(?:Object\.freeze\(\s*)?\{/],
      ["a table looked up by a name in brackets: use .get or .has", /\b[A-Z][A-Z0-9_]*\s*\[/],
    ]) {
      const at = code.search(pattern);
      assert.equal(at, -1, `${file}: ${what}: …${code.slice(Math.max(0, at - 40), at + 40)}…`);
    }
  }
});
