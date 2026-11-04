// Where the package finds this machine's programs: the platform package's name, the Unbrowse app and the folder the
// programs are in, each as the environment names them, and the unbrowse-node program a client starts. (Where the skill
// is, relative to the built package, is cli.test.ts's: it runs the command as installed.)
import { test, afterEach } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { appBundle, binDir, exe, nodeProgram, platformPackage, programFor } from "../src/programs.js";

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

test("start and the node's own commands go to the node; the rest to unb", () => {
  assert.deepEqual(programFor(["start"]), { program: "unbrowse-node", args: [] });
  assert.deepEqual(programFor(["wallet", "show"]), { program: "unbrowse-node", args: ["wallet", "show"] });
  // Bounties are the owner's, signed by the node's key: `unbrowse bounty post "index facebook" 2000`.
  assert.deepEqual(programFor(["bounty", "post", "index facebook", "2000"]), { program: "unbrowse-node", args: ["bounty", "post", "index facebook", "2000"] });
  // Imports run on the node from a shell, with no window: passwords under vault, cookies under session, passkeys under passkey.
  assert.deepEqual(programFor(["vault", "import", "export.csv"]), { program: "unbrowse-node", args: ["vault", "import", "export.csv"] });
  assert.deepEqual(programFor(["session", "import", "github.com", "--from", "cookies.txt"]), {
    program: "unbrowse-node",
    args: ["session", "import", "github.com", "--from", "cookies.txt"],
  });
  assert.deepEqual(programFor(["terms", "accept"]), { program: "unbrowse-node", args: ["terms", "accept"] });
  // The browser add-on is the node's to fetch and keep.
  assert.deepEqual(programFor(["browser", "install"]), { program: "unbrowse-node", args: ["browser", "install"] });
  assert.deepEqual(programFor(["browser", "remove", "--chromium"]), { program: "unbrowse-node", args: ["browser", "remove", "--chromium"] });
  assert.deepEqual(programFor(["network", "off"]), { program: "unbrowse-node", args: ["network", "off"] });
  assert.deepEqual(programFor(["share", "used"]), { program: "unbrowse-node", args: ["share", "used"] });
  assert.deepEqual(programFor(["sign-in"]), { program: "unbrowse-node", args: ["sign-in"] });
  // Which chain the node runs on, and deploying the shared contracts to it, are the node's.
  assert.deepEqual(programFor(["chain", "arc-testnet"]), { program: "unbrowse-node", args: ["chain", "arc-testnet"] });
  assert.deepEqual(programFor(["chain", "deploy"]), { program: "unbrowse-node", args: ["chain", "deploy"] });
  assert.deepEqual(programFor(["passkey", "import", "bitwarden.json"]), { program: "unbrowse-node", args: ["passkey", "import", "bitwarden.json"] });
  assert.deepEqual(programFor(["passkey", "list"]), { program: "unbrowse-node", args: ["passkey", "list"] });
  assert.deepEqual(programFor(["session", "import", "github.com"]), { program: "unbrowse-node", args: ["session", "import", "github.com"] });
  assert.deepEqual(programFor(["telemetry", "off"]), { program: "unbrowse-node", args: ["telemetry", "off"] });
  assert.deepEqual(programFor(["reports", "off"]), { program: "unbrowse-node", args: ["reports", "off"] });
  // The commands the node tells its owner to run.
  assert.deepEqual(programFor(["update"]), { program: "unbrowse-node", args: ["update"] });
  assert.deepEqual(programFor(["update", "channel", "canary"]), { program: "unbrowse-node", args: ["update", "channel", "canary"] });
  assert.deepEqual(programFor(["restart"]), { program: "unbrowse-node", args: ["restart"] });
  // The most the node pays to fetch one route is the owner's setting, shown or set on the node.
  assert.deepEqual(programFor(["max-fetch"]), { program: "unbrowse-node", args: ["max-fetch"] });
  assert.deepEqual(programFor(["max-fetch", "0.1"]), { program: "unbrowse-node", args: ["max-fetch", "0.1"] });
  assert.deepEqual(programFor(["domain", "prove-http", "shop.example"]), { program: "unbrowse-node", args: ["domain", "prove-http", "shop.example"] });
  assert.deepEqual(programFor([]), { program: "unb", args: [] }, "no command: unb says what it takes");
  assert.deepEqual(programFor(["do", "search", "--url", "https://x.test"]), {
    program: "unb",
    args: ["do", "search", "--url", "https://x.test"],
  });
});
