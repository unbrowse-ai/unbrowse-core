// The `unbrowse` command: which program each command goes to, that it runs the programs it finds with the caller's
// arguments and exit code, and that it puts the skill where it's asked.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { NODE_COMMANDS } from "../src/programs.js";

// The command as the package installs it: the built bin, run as its own process.
const cli = fileURLToPath(new URL("../../dist/cli.js", import.meta.url));

test("help lists every command the node takes, from the one list the routing reads", () => {
  const r = spawnSync(process.execPath, [cli, "help"]);
  assert.equal(r.status, 0);
  const listed = /node commands: (.*)/.exec(r.stdout.toString())?.[1]?.split(", ");
  assert.deepEqual(listed, [...NODE_COMMANDS].sort());
});

test("runs the program it finds, with the caller's arguments and exit code", () => {
  const bin = mkdtempSync(join(tmpdir(), "unbrowse-bin-"));
  const said = join(bin, "said");
  for (const p of ["unbrowse-node", "unb"]) {
    writeFileSync(join(bin, p), `#!/bin/sh\necho "${p} $*" > "${said}"\nexit 3\n`, { mode: 0o644 });
  }
  const r = spawnSync(process.execPath, [cli, "do", "search", "hn"], { env: { ...process.env, UNBROWSE_BIN: bin } });
  assert.equal(r.status, 3);
  assert.equal(readFileSync(said, "utf8").trim(), "unb do search hn");
  spawnSync(process.execPath, [cli, "start"], { env: { ...process.env, UNBROWSE_BIN: bin } });
  assert.equal(readFileSync(said, "utf8").trim(), "unbrowse-node");
});

test("puts the skill where it's asked", () => {
  const to = join(mkdtempSync(join(tmpdir(), "unbrowse-skill-")), "unbrowse");
  const r = spawnSync(process.execPath, [cli, "skill", to]);
  assert.equal(r.status, 0, r.stderr.toString());
  assert.match(readFileSync(join(to, "SKILL.md"), "utf8"), /^---\nname: unbrowse\n/);
});

test("replaces an earlier skill of the same name whole", () => {
  const to = join(mkdtempSync(join(tmpdir(), "unbrowse-skill-")), "unbrowse");
  mkdirSync(join(to, "references"), { recursive: true });
  writeFileSync(join(to, "references", "old.md"), "an earlier skill's page");
  assert.equal(spawnSync(process.execPath, [cli, "skill", to]).status, 0);
  assert.ok(!existsSync(join(to, "references")));
  assert.ok(existsSync(join(to, "SKILL.md")));
});

test("a missing program is said plainly", () => {
  const r = spawnSync(process.execPath, [cli, "whoami"], { env: { ...process.env, UNBROWSE_BIN: join(tmpdir(), "nowhere") } });
  assert.equal(r.status, 127);
  assert.match(r.stderr.toString(), /can't run unb/);
  assert.ok(!existsSync(join(tmpdir(), "nowhere")));
});

/** A stand-in Unbrowse.app: the window and the programs in Contents/MacOS, each writing what it was run with. */
function fakeApp() {
  const app = join(mkdtempSync(join(tmpdir(), "unbrowse-app-")), "Unbrowse.app");
  const bin = join(app, "Contents", "MacOS");
  mkdirSync(bin, { recursive: true });
  const said = join(app, "said");
  for (const p of ["unbrowse-window", "unbrowse-node", "unb"]) {
    writeFileSync(join(bin, p), `#!/bin/sh\necho "${p} $*" > "${said}"\nexit 3\n`, { mode: 0o644 });
  }
  return { app, bin, said };
}

test("the programs run from inside the app the package brings", () => {
  const { app, bin, said } = fakeApp();
  const env: NodeJS.ProcessEnv = { ...process.env, UNBROWSE_APP: app };
  delete env.UNBROWSE_BIN;
  assert.ok(existsSync(join(bin, "unb")));
  const r = spawnSync(process.execPath, [cli, "whoami"], { env });
  assert.equal(r.status, 3, r.stderr.toString());
  assert.equal(readFileSync(said, "utf8").trim(), "unb whoami");
});

test("unbrowse app says plainly when there's no app to open", () => {
  const env = { ...process.env, UNBROWSE_APP: join(tmpdir(), "no-such", "Unbrowse.app") };
  const r = spawnSync(process.execPath, [cli, "app"], { env });
  assert.equal(r.status, 1);
  assert.match(r.stderr.toString(), /no Unbrowse app here/);
});

test("without an app bundle, unbrowse app starts the window beside the programs, as on Linux and Windows", async () => {
  const bin = mkdtempSync(join(tmpdir(), "unbrowse-bin-"));
  const said = join(bin, "said");
  writeFileSync(join(bin, "unbrowse-window"), `#!/bin/sh\necho "unbrowse-window $*" > "${said}"\n`, { mode: 0o644 });
  const env = { ...process.env, UNBROWSE_APP: join(tmpdir(), "no-such", "Unbrowse.app"), UNBROWSE_BIN: bin };
  const r = spawnSync(process.execPath, [cli, "app"], { env });
  assert.equal(r.status, 0, r.stderr.toString());
  // The window runs on its own, after the command has returned.
  for (let i = 0; i < 50 && !existsSync(said); i++) await new Promise((ok) => setTimeout(ok, 50));
  assert.equal(readFileSync(said, "utf8").trim(), "unbrowse-window");
});

test("a skill that can't be put where asked is said plainly, not thrown", () => {
  const blocker = join(mkdtempSync(join(tmpdir(), "unbrowse-skill-")), "a-file");
  writeFileSync(blocker, "not a folder");
  const r = spawnSync(process.execPath, [cli, "skill", join(blocker, "unbrowse")]);
  assert.equal(r.status, 1);
  assert.match(r.stderr.toString(), /^unbrowse: can't put the skill there/);
});
