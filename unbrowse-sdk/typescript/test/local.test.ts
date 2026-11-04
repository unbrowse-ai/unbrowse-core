// `unbrowse/local`: what the node on this machine keeps for its owner, read from a home made for each test.
import { test, afterEach } from "node:test";
import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { nodeAddress, nodeHome, nodePort, ownerToken } from "../src/local.js";
import { AuthenticationError } from "../src/errors.js";

const saved = { UNBROWSE_HOME: process.env.UNBROWSE_HOME, UNBROWSE_PORT: process.env.UNBROWSE_PORT, UNBROWSE_NODE: process.env.UNBROWSE_NODE };

afterEach(() => {
  for (const [k, v] of Object.entries(saved)) {
    if (v === undefined) delete process.env[k];
    else process.env[k] = v;
  }
});

const freshHome = () => mkdtempSync(join(tmpdir(), "unbrowse-home-"));

test("the home is UNBROWSE_HOME, else ~/.unbrowse", () => {
  process.env.UNBROWSE_HOME = "/srv/unbrowse";
  assert.equal(nodeHome(), "/srv/unbrowse");
  delete process.env.UNBROWSE_HOME;
  assert.equal(nodeHome(), join(homedir(), ".unbrowse"));
  process.env.UNBROWSE_HOME = "";
  assert.equal(nodeHome(), join(homedir(), ".unbrowse"), "set but empty is unset");
});

test("local reads the token and port where the node keeps them", () => {
  delete process.env.UNBROWSE_PORT;
  delete process.env.UNBROWSE_NODE;
  const home = freshHome();
  assert.equal(ownerToken(home), undefined, "a node that never ran here has no token");
  assert.equal(nodePort(home), 7788);
  writeFileSync(join(home, "owner.token"), "abc123\n");
  writeFileSync(join(home, "settings.json"), JSON.stringify({ api_port: 7790 }));
  assert.equal(ownerToken(home), "abc123");
  assert.equal(nodePort(home), 7790);
  assert.equal(nodeAddress(home), "http://127.0.0.1:7790");
});

test("an empty token file is no token", () => {
  const home = freshHome();
  writeFileSync(join(home, "owner.token"), "\n");
  assert.equal(ownerToken(home), undefined);
});

test("a token file that is there but can't be read says so, rather than reading as no token", { skip: process.getuid?.() === 0 && "root reads any file" }, () => {
  const home = freshHome();
  writeFileSync(join(home, "owner.token"), "abc123\n");
  chmodSync(join(home, "owner.token"), 0o000);
  assert.throws(
    () => ownerToken(home),
    (e: unknown) => e instanceof AuthenticationError && e.status === 0 && /can't read the owner's token at .*owner\.token/.test(e.message) && (e.cause as { code?: string }).code === "EACCES",
  );
});

test("settings that don't read give the port the node itself listens on then", () => {
  delete process.env.UNBROWSE_PORT;
  const home = freshHome();
  writeFileSync(join(home, "settings.json"), "{ not json");
  assert.equal(nodePort(home), 7788, "the node reads such settings as its defaults");
  writeFileSync(join(home, "settings.json"), JSON.stringify({ api_port: "7790" }));
  assert.equal(nodePort(home), 7788, "a port that isn't a number");
  writeFileSync(join(home, "settings.json"), JSON.stringify({ api_port: 70000 }));
  assert.equal(nodePort(home), 7788, "a port out of range");
  writeFileSync(join(home, "settings.json"), "null");
  assert.equal(nodePort(home), 7788);
});

test("UNBROWSE_PORT and UNBROWSE_NODE name the node over its settings", () => {
  const home = freshHome();
  writeFileSync(join(home, "settings.json"), JSON.stringify({ api_port: 7790 }));
  process.env.UNBROWSE_PORT = "7801";
  assert.equal(nodePort(home), 7801);
  process.env.UNBROWSE_PORT = "not a port";
  assert.equal(nodePort(home), 7790, "a port the environment can't mean is passed over");
  process.env.UNBROWSE_NODE = "http://10.0.0.5:7788";
  assert.equal(nodeAddress(home), "http://10.0.0.5:7788");
});
