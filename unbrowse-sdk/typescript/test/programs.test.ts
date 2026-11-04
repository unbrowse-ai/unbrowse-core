// Where the package finds this machine's programs: the platform package's name, the Unbrowse app and the folder the
// programs are in, each as the environment names them, and the unbrowse-node program a client starts. (Where the skill
// is, relative to the built package, is cli.test.ts's: it runs the command as installed.)
import { test, afterEach } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { appBundle, binDir, exe, nodeProgram, platformPackage } from "../src/programs.js";

const saved = { UNBROWSE_APP: process.env.UNBROWSE_APP, UNBROWSE_BIN: process.env.UNBROWSE_BIN };

afterEach(() => {
  for (const [k, v] of Object.entries(saved)) {
    if (v === undefined) delete process.env[k];
    else process.env[k] = v;
  }
});

/** A stand-in Unbrowse.app: the window and the node in Contents/MacOS. */
function fakeApp(): { app: string; bin: string } {
  const app = join(mkdtempSync(join(tmpdir(), "unbrowse-app-")), "Unbrowse.app");
  const bin = join(app, "Contents", "MacOS");
  mkdirSync(bin, { recursive: true });
  for (const p of ["unbrowse-window", "unbrowse-node"]) writeFileSync(join(bin, p), "#!/bin/sh\n", { mode: 0o755 });
  return { app, bin };
}

test("the platform package is named for the platform and the processor", () => {
  assert.equal(platformPackage("darwin", "arm64"), "@unbrowse/darwin-arm64");
  assert.equal(platformPackage("linux", "x64"), "@unbrowse/linux-x64");
  assert.equal(platformPackage("win32", "x64"), "@unbrowse/win32-x64");
  assert.equal(platformPackage(), `@unbrowse/${process.platform}-${process.arch}`);
});

test("a program's file name ends in .exe on Windows alone", () => {
  assert.equal(exe("unb", "win32"), "unb.exe");
  assert.equal(exe("unb", "linux"), "unb");
  assert.equal(exe("unb", "darwin"), "unb");
});

test("UNBROWSE_APP names the app, and the programs are inside it", () => {
  const { app, bin } = fakeApp();
  delete process.env.UNBROWSE_BIN;
  process.env.UNBROWSE_APP = app;
  assert.equal(appBundle(), app);
  assert.equal(binDir(), bin);
});

test("an app without its window isn't the app", () => {
  const { app } = fakeApp();
  process.env.UNBROWSE_APP = join(app, "..", "Elsewhere.app");
  assert.equal(appBundle(), undefined);
});

test("UNBROWSE_BIN names the programs' folder over any app", () => {
  const { app } = fakeApp();
  process.env.UNBROWSE_APP = app;
  process.env.UNBROWSE_BIN = "/opt/unbrowse/bin";
  assert.equal(binDir(), "/opt/unbrowse/bin");
});

test("the node program is the one named when it is there, else the one in the programs' folder", () => {
  const { app, bin } = fakeApp();
  process.env.UNBROWSE_APP = app;
  delete process.env.UNBROWSE_BIN;
  assert.equal(nodeProgram(), join(bin, "unbrowse-node"));
  const own = join(mkdtempSync(join(tmpdir(), "unbrowse-own-")), "my-node");
  writeFileSync(own, "#!/bin/sh\n", { mode: 0o755 });
  assert.equal(nodeProgram(own), own);
  assert.equal(nodeProgram(join(tmpdir(), "no-such-node")), join(bin, "unbrowse-node"), "a program that isn't there is passed over");
  process.env.UNBROWSE_BIN = join(tmpdir(), "no-such-folder");
  assert.equal(nodeProgram(), undefined, "no program anywhere");
});

