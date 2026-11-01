// The update metadata the release writes (updates.mjs), with test keys from fixed seeds: never a release key. The files
// it writes for one release after another are the fixture the node's own test checks
// (unbrowse-node/app/tests/fixtures/updates, `the_node_reads_the_metadata_the_release_script_signs` in update.rs), so the
// two can't drift apart. `UNBROWSE_WRITE_FIXTURES=1 node --test .github/scripts/test/` writes the fixture again.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { PROMOTE_AFTER, canonical, main, signedBy, testKey } from "../updates.mjs";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const fixture = join(repo, "unbrowse-node", "app", "tests", "fixtures", "updates");
const NOW = 1_789_900_000;

const pem = (seed) => testKey(seed).key.export({ type: "pkcs8", format: "pem" });
const [release, rootA, rootB, targetsKey, timestampKey, stranger] = [1, 2, 3, 4, 5, 6].map(testKey);

/** A folder with a release's manifest, as pack-platforms.sh writes it. */
function dist(dir, version) {
  const d = join(dir, `dist-${version}`);
  mkdirSync(d, { recursive: true });
  const platforms = Object.fromEntries(
    ["darwin-arm64", "linux-x64"].map((p) => [p, { name: `@unbrowse/${p}`, integrity: `sha512-${Buffer.from(`${p} ${version}`).toString("base64")}` }]),
  );
  writeFileSync(join(d, "manifest.json"), JSON.stringify({ version, min_version: "13.0.0", platforms }));
  return d;
}

/** A scratch folder where root 2 (two of three root keys, new targets and timestamp keys) is signed and kept. */
async function world() {
  const dir = mkdtempSync(join(tmpdir(), "updates-test-"));
  const roots = join(dir, "roots");
  mkdirSync(roots);
  const opts = ["--roots", roots, "--release-key", release.id];
  const file = join(roots, "2.root.json");
  await main(["root-new", file, "--root", `${rootA.id},${rootB.id}:2`, "--targets", `${targetsKey.id}:1`, "--timestamp", `${timestampKey.id}:1`, ...opts, "--now", String(NOW)]);
  for (const seed of [1, 2, 3]) {
    writeFileSync(join(dir, `${seed}.pem`), pem(seed));
    await main(["root-sign", file, join(dir, `${seed}.pem`), ...opts]);
  }
  process.env.UNBROWSE_TARGETS_KEY = pem(4);
  process.env.UNBROWSE_TIMESTAMP_KEY = pem(5);
  delete process.env.UNBROWSE_RELEASE_KEY;
  delete process.env.GITHUB_REPOSITORY;
  const empty = join(dir, "none");
  mkdirSync(empty);
  // The clock is NOW unless a step names another: `at(when)`.
  return { dir, opts: [...opts, "--now", String(NOW)], at: (when) => [...opts, "--now", String(when)], empty };
}

const read = (dir, f) => JSON.parse(readFileSync(join(dir, f), "utf8"));

test("a release names its browser add-on's packages beside the node's, and one without names none", async () => {
  const { dir, opts, empty } = await world();
  const d = dist(dir, "13.7.0");
  const m = read(d, "manifest.json");
  m.browsers = { "linux-x64": { name: "@unbrowse/browser-linux-x64", integrity: `sha512-${Buffer.from("browser").toString("base64")}` } };
  writeFileSync(join(d, "manifest.json"), JSON.stringify(m));
  const out = join(dir, "with-browser");
  await main(["release", "13.7.0", d, "--from", empty, "--out", out, ...opts]);
  assert.deepEqual(read(out, "targets.json").signed.releases["13.7.0"].browsers, m.browsers);
  const old = join(dir, "old");
  await main(["release", "13.5.0", dist(dir, "13.5.0"), "--from", empty, "--out", old, ...opts]);
  assert.equal(read(old, "targets.json").signed.releases["13.5.0"].browsers, undefined);
});

test("the canonical bytes sort every key and drop space, as the node's do", () => {
  assert.equal(canonical({ b: [1, { z: "é\n", a: null }], a: true }), '{"a":true,"b":[1,{"a":null,"z":"é\\n"}]}');
});

test("a release goes to canary, stable keeps its release, and the files are the node's fixture", async () => {
  const { dir, opts, empty } = await world();
  const first = join(dir, "first");
  await main(["release", "13.5.0", dist(dir, "13.5.0"), "--from", empty, "--out", first, ...opts]);
  assert.equal(read(first, "targets.json").signed.channels.stable, "13.5.0", "the first release is stable's");
  const second = join(dir, "second");
  await main(["release", "13.6.0", dist(dir, "13.6.0"), "--from", first, "--out", second, ...opts]);
  const t = read(second, "targets.json").signed;
  assert.deepEqual(t.channels, { stable: "13.5.0", canary: "13.6.0" });
  assert.equal(t.canary_share, 10);
  assert.deepEqual(Object.keys(t.releases).sort(), ["13.5.0", "13.6.0"]);
  assert.equal(read(second, "timestamp.json").signed.version, 2);
  assert.equal(read(second, "package.json").version, "1.0.2");
  for (const f of ["root/2.root.json", "targets.json", "timestamp.json"]) {
    const made = readFileSync(join(second, f));
    if (process.env.UNBROWSE_WRITE_FIXTURES) {
      mkdirSync(dirname(join(fixture, f)), { recursive: true });
      writeFileSync(join(fixture, f), made);
    }
    assert.deepEqual(made, readFileSync(join(fixture, f)), `${f} differs from the node's fixture: UNBROWSE_WRITE_FIXTURES=1 writes it again`);
  }
});

test("a targets or timestamp key the trusted root doesn't name is refused before anything is written", async () => {
  const { dir, opts, empty } = await world();
  process.env.UNBROWSE_TARGETS_KEY = pem(6);
  await assert.rejects(main(["release", "13.5.0", dist(dir, "13.5.0"), "--from", empty, "--out", join(dir, "x"), ...opts]), /isn't a targets key root 2 names/);
  process.env.UNBROWSE_TARGETS_KEY = pem(4);
  process.env.UNBROWSE_TIMESTAMP_KEY = pem(1);
  await assert.rejects(main(["release", "13.5.0", dist(dir, "13.5.0"), "--from", empty, "--out", join(dir, "x"), ...opts]), /isn't a timestamp key root 2 names/);
  assert.ok(stranger.id);
});

test("a root signed by too few keys is refused", async () => {
  const { dir, opts } = await world();
  const roots = opts[1];
  const r = read(roots, "2.root.json");
  r.signatures = r.signatures.filter((s) => s.keyid !== rootB.id);
  writeFileSync(join(roots, "2.root.json"), JSON.stringify(r));
  await assert.rejects(main(["refresh", "--from", dir, "--out", join(dir, "x"), ...opts]), /isn't signed by enough of its own keys/);
});

test("a halt stops both channels until it is lifted, and promotion and the share move only what they say", async () => {
  const { dir, opts, at: clock, empty } = await world();
  const step = async (name, args, from) => {
    await main([...args, "--from", from, "--out", join(dir, name), ...opts]);
    return join(dir, name);
  };
  let at = await step("a", ["release", "13.5.0", dist(dir, "13.5.0")], empty);
  at = await step("b", ["release", "13.6.0", dist(dir, "13.6.0")], at);
  at = await step("c", ["halt", "13.6.0", "loses", "calls"], at);
  assert.equal(read(at, "targets.json").signed.halt, "13.6.0 loses calls");
  // While halted, a day's refresh never promotes canary.
  await main(["refresh", "--from", at, "--out", join(dir, "d"), ...clock(NOW + PROMOTE_AFTER + 1)]);
  assert.equal(read(join(dir, "d"), "targets.json").signed.channels.stable, "13.5.0");
  at = await step("e", ["resume"], at);
  assert.equal(read(at, "targets.json").signed.halt, null);
  at = await step("f", ["share", "50"], at);
  assert.equal(read(at, "targets.json").signed.canary_share, 50);
  await assert.rejects(step("g", ["promote", "13.5.0"], at), /isn't canary's release/);
  at = await step("h", ["promote", "13.6.0"], at);
  const t = read(at, "targets.json").signed;
  assert.deepEqual(t.channels, { stable: "13.6.0", canary: null });
  assert.deepEqual(Object.keys(t.releases), ["13.6.0"], "only the releases a channel names are kept");
  assert.ok(signedBy(read(at, "targets.json"), { keys: [targetsKey.id], threshold: 1 }));
});

test("the daily refresh signs a new timestamp, and promotes canary once it has run unhalted long enough", async () => {
  const { dir, opts, at: clock, empty } = await world();
  let at = join(dir, "a");
  await main(["release", "13.5.0", dist(dir, "13.5.0"), "--from", empty, "--out", at, ...opts]);
  await main(["release", "13.6.0", dist(dir, "13.6.0"), "--from", at, "--out", (at = join(dir, "b")), ...opts]);
  const soon = join(dir, "soon");
  await main(["refresh", "--from", at, "--out", soon, ...clock(NOW + 3600)]);
  assert.equal(read(soon, "targets.json").signed.channels.stable, "13.5.0");
  assert.deepEqual(readFileSync(join(soon, "targets.json")), readFileSync(join(at, "targets.json")), "the same targets, under a new timestamp");
  assert.equal(read(soon, "timestamp.json").signed.version, 3);
  const due = join(dir, "due");
  await main(["refresh", "--from", at, "--out", due, ...clock(NOW + PROMOTE_AFTER)]);
  assert.equal(read(due, "targets.json").signed.channels.stable, "13.6.0");
});
