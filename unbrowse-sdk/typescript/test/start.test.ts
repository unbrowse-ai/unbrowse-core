// Starting the node for a client (`Unbrowse.start`, `autoStart`), against a stub `unbrowse-node`: a small program that
// answers as the node does (the proof, whoami with no browser) on UNBROWSE_PORT, and `agent token` as the node's CLI
// does, exiting 3 until its first key is made.
import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import type { AddressInfo } from "node:net";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Unbrowse, NodeConnectionError } from "../src/index.js";
import { planStart } from "../src/start.js";

let dir: string;
let program: string;

// The token is made of parts at runtime, as the node derives one; it is no real key.
const TOKEN = ["stub", "agent", Date.now().toString(36)].join("-");

const STUB = `#!/usr/bin/env node
const http = require("node:http");
const fs = require("node:fs");
const path = require("node:path");
const home = process.env.UNBROWSE_HOME;
fs.mkdirSync(home, { recursive: true });
const log = (what) => fs.appendFileSync(path.join(home, "stub.log"), what + "\\n");
if (process.argv[2] === "agent" && process.argv[3] === "token") {
  // The first key exists once the node has been up a moment.
  if (!fs.existsSync(path.join(home, "key-made"))) { console.error("no live agent key yet"); process.exit(3); }
  console.log(process.env.STUB_TOKEN);
  process.exit(0);
}
log("started " + (process.env.UNBROWSE_BROWSER || ""));
const port = Number(process.env.UNBROWSE_PORT);
http.createServer((req, res) => {
  const url = new URL(req.url, "http://x");
  res.setHeader("content-type", "application/json");
  if (url.pathname === "/v1/node/proof") return res.end(JSON.stringify({ address: "0x1", signature: "0x2", agents: [] }));
  if (req.headers.authorization !== "Bearer " + process.env.STUB_TOKEN) { res.statusCode = 401; return res.end(JSON.stringify({ error: "unknown, revoked or expired agent key" })); }
  if (url.pathname === "/v1/whoami") return res.end(JSON.stringify({ agent: "agent", address: "0xabc", node: "stub", browser: "missing", browser_fetch: true }));
  res.statusCode = 404; res.end(JSON.stringify({ error: "no such route" }));
}).listen(port, "127.0.0.1", () => setTimeout(() => fs.writeFileSync(path.join(home, "key-made"), "1"), 300));
process.on("SIGTERM", () => { log("stopped"); process.exit(0); });
`;

async function freePort(): Promise<number> {
  const s = http.createServer();
  await new Promise<void>((r) => s.listen(0, "127.0.0.1", r));
  const port = (s.address() as AddressInfo).port;
  await new Promise((r) => s.close(r));
  return port;
}

async function answers(port: number): Promise<boolean> {
  try {
    await fetch(`http://127.0.0.1:${port}/v1/node/proof?challenge=00`);
    return true;
  } catch {
    return false;
  }
}

before(() => {
  dir = mkdtempSync(join(tmpdir(), "unbrowse-start-"));
  program = join(dir, "unbrowse-node");
  writeFileSync(program, STUB);
  chmodSync(program, 0o755);
});

after(() => rmSync(dir, { recursive: true, force: true }));

const home = (name: string): string => {
  const h = join(dir, name);
  rmSync(h, { recursive: true, force: true });
  return h;
};

test("start runs the node with no browser, waits for it, reads its token, and close stops it", async () => {
  const port = await freePort();
  const h = home("fresh");
  const node = await Unbrowse.start({ program, home: h, port, env: { STUB_TOKEN: TOKEN, UNBROWSE_BROWSER: join(dir, "nowhere") } });
  assert.equal(node.baseUrl, `http://127.0.0.1:${port}`);
  const who = await node.whoami();
  assert.equal(who.node, "stub");
  assert.deepEqual(await node.capabilities(), { browser: "missing", fetchesBrowser: true, takesBrowserOption: true, browserOption: true });
  assert.match(readFileSync(join(h, "stub.log"), "utf8"), /started .*nowhere/, "the node got the environment it was given");
  await node.close();
  assert.equal(await answers(port), false, "close stopped the node it started");
  assert.match(readFileSync(join(h, "stub.log"), "utf8"), /stopped/);
  await node.close();
});

test("start uses a node that is running already, and close leaves it running", async () => {
  const port = await freePort();
  const h = home("running");
  const first = await Unbrowse.start({ program, home: h, port, env: { STUB_TOKEN: TOKEN } });
  const second = await Unbrowse.start({ program, home: h, port, env: { STUB_TOKEN: TOKEN } });
  assert.equal((await second.whoami()).node, "stub");
  assert.equal(readFileSync(join(h, "stub.log"), "utf8").match(/started/g)?.length, 1, "only one node was started");
  await second.close();
  assert.equal(await answers(port), true, "a node the client didn't start keeps running");
  await first.close();
  assert.equal(await answers(port), false);
});

test("autoStart starts the node on the first request", async () => {
  const port = await freePort();
  const h = home("auto");
  const node = new Unbrowse({ autoStart: { program, home: h, port, env: { STUB_TOKEN: TOKEN } } });
  assert.equal(await answers(port), false, "nothing starts before a request");
  assert.equal((await node.whoami()).agent, "agent");
  assert.ok(existsSync(join(h, "stub.log")));
  await node.close();
  assert.equal(await answers(port), false);
});

test("with no node running and no node program, start says how to get one", async () => {
  const port = await freePort();
  const was = process.env.UNBROWSE_BIN;
  process.env.UNBROWSE_BIN = join(dir, "no-such-folder");
  try {
    await assert.rejects(Unbrowse.start({ home: home("none"), port }), (e) => e instanceof NodeConnectionError && /npm install -g unbrowse/.test(e.message) && /UNBROWSE_BIN/.test(e.message));
  } finally {
    if (was === undefined) delete process.env.UNBROWSE_BIN;
    else process.env.UNBROWSE_BIN = was;
  }
});

test("a node that exits before it answers is said, with what it wrote", async () => {
  const port = await freePort();
  const broken = join(dir, "broken-node");
  writeFileSync(broken, `#!/usr/bin/env node\nconsole.error("settings written by a newer node");\nprocess.exit(1);\n`);
  chmodSync(broken, 0o755);
  await assert.rejects(Unbrowse.start({ program: broken, home: home("broken"), port, readyTimeoutMs: 10_000 }), (e) => e instanceof NodeConnectionError && /newer node/.test(e.message));
});

test("the address is the one given, else this machine's on the home or port named, else UNBROWSE_NODE", () => {
  const was = process.env.UNBROWSE_NODE;
  process.env.UNBROWSE_NODE = "http://127.0.0.1:7901/";
  try {
    const h = home("endpoint");
    assert.equal(planStart({ baseUrl: "http://127.0.0.1:7999/", home: h }).baseUrl, "http://127.0.0.1:7999", "given, without its trailing slash");
    assert.equal(planStart({ port: 7902 }).baseUrl, "http://127.0.0.1:7902", "a port named here is this machine's");
    assert.equal(planStart({ home: h }).baseUrl, "http://127.0.0.1:7788", "a home named here: its port");
    assert.equal(planStart({}).baseUrl, "http://127.0.0.1:7901", "else the environment's node");
  } finally {
    if (was === undefined) delete process.env.UNBROWSE_NODE;
    else process.env.UNBROWSE_NODE = was;
  }
});

test("a node started gets the home, the port and the environment it was given", () => {
  const h = home("env");
  const at = planStart({ home: h, port: 7903, env: { UNBROWSE_BROWSER: "/opt/chrome" }, program, readyTimeoutMs: 5 });
  assert.deepEqual([at.nodeEnv.UNBROWSE_HOME, at.nodeEnv.UNBROWSE_PORT, at.nodeEnv.UNBROWSE_BROWSER], [h, "7903", "/opt/chrome"]);
  assert.equal(at.program, program);
  assert.ok(at.deadline <= Date.now() + 5);
  assert.equal(planStart({ home: h }).nodeEnv.UNBROWSE_PORT, process.env.UNBROWSE_PORT, "no port named: none set beyond the environment's");
});

test("an unbrowse-node asked for that isn't there is said, by its path, never swapped for another", async () => {
  const port = await freePort();
  const missing = join(dir, "no-such-node");
  await assert.rejects(Unbrowse.start({ program: missing, home: home("missing"), port }), (e: unknown) => e instanceof NodeConnectionError && e.message.includes(missing));
});
