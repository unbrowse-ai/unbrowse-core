// The check that npm can take a release, run before anything is built or tagged, against a registry on this machine.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { machinesIn, packagesOf, survey, verdict } from "../npm-preflight.mjs";

const scripts = resolve(dirname(fileURLToPath(import.meta.url)), "..");

test("every package a release publishes is asked about, from the machines the release packs", () => {
  const machines = machinesIn(readFileSync(join(scripts, "pack-platforms.sh"), "utf8"));
  assert.deepEqual(machines, ["darwin-arm64", "darwin-x64", "linux-x64", "linux-arm64", "win32-x64"]);
  const names = packagesOf(machines);
  assert.equal(names.length, 12);
  for (const n of ["unbrowse", "@unbrowse/updates", "@unbrowse/darwin-arm64", "@unbrowse/browser-win32-x64"]) assert.ok(names.includes(n), n);
});

test("one message names every package npm doesn't have, not the first alone", async () => {
  const names = ["unbrowse", "@unbrowse/darwin-arm64", "@unbrowse/linux-x64", "@unbrowse/updates"];
  const found = await survey(names, async (n) => (n === "unbrowse" ? 200 : 404));
  assert.deepEqual(found, { missing: ["@unbrowse/darwin-arm64", "@unbrowse/linux-x64", "@unbrowse/updates"], unknown: [] });
  const { lines, ok } = verdict(found, "owner/repo");
  assert.equal(ok, false);
  assert.equal(lines.length, 1);
  assert.match(lines[0], /^::error::npm has no @unbrowse\/darwin-arm64, @unbrowse\/linux-x64, @unbrowse\/updates \(3 packages\)/);
  assert.match(lines[0], /owner\/repo/);
  assert.match(lines[0], /OPERATIONS\.md §10/);
});

test("a registry that doesn't answer warns and stops nothing: only a package it says it hasn't got does", async () => {
  const found = await survey(["a", "b", "c"], async (n) => {
    if (n === "a") throw new Error("reset");
    return n === "b" ? 503 : 200;
  });
  assert.deepEqual(found, { missing: [], unknown: ["a", "b"] });
  const { lines, ok } = verdict(found, "owner/repo");
  assert.equal(ok, true);
  assert.match(lines[0], /^::warning::/);
});

/** The script as CI runs it, against a registry answering 404 for what `has` leaves out. */
async function run(has) {
  const asked = [];
  const server = createServer((req, res) => {
    const name = decodeURIComponent(req.url.slice(1));
    asked.push(name);
    res.statusCode = has(name) ? 200 : 404;
    res.end("{}");
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const child = spawn(process.execPath, [join(scripts, "npm-preflight.mjs")], { env: { ...process.env, UNBROWSE_REGISTRY: `http://127.0.0.1:${server.address().port}/`, GITHUB_REPOSITORY: "owner/repo" } });
  let out = "";
  child.stdout.on("data", (d) => (out += d));
  const code = await new Promise((r) => child.on("close", r));
  server.close();
  return { code, out, asked };
}

test("the script fails with the whole list when npm lacks packages, and passes once it has them", async () => {
  const bare = await run((n) => n === "unbrowse");
  assert.equal(bare.code, 1, bare.out);
  assert.equal(bare.asked.length, 12);
  assert.match(bare.out, /\(11 packages\)/);
  const ready = await run(() => true);
  assert.equal(ready.code, 0, ready.out);
  assert.doesNotMatch(ready.out, /::error::/);
});

test("the release asks before its first build, and only when it has something to release", () => {
  const release = readFileSync(join(scripts, "..", "workflows", "release.yml"), "utf8");
  const asks = release.indexOf("node .github/scripts/npm-preflight.mjs");
  assert.ok(asks > 0 && asks < release.indexOf("\n  programs:\n"), "it runs in the version job");
  assert.match(release.slice(release.lastIndexOf("- name:", asks), asks), /if: steps\.next\.outputs\.version != ''/, "a commit that says Release: none isn't failed for it");
});
