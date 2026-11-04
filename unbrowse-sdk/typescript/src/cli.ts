#!/usr/bin/env node
// `unbrowse`: the one command the package installs. It opens the window and runs the node and its programs, which come
// in the platform package beside this one (`@unbrowse/darwin-arm64`, `@unbrowse/linux-x64`, `@unbrowse/win32-x64`, …):
// on a Mac as Unbrowse.app, the window with the node and `unb` beside it in Contents/MacOS; elsewhere the same programs
// in `bin`. They are kept together because each looks for the next beside itself. The browser is an add-on the node
// fetches when a goal first needs it, or `unbrowse browser install` fetches now: no install downloads it.
//
//   unbrowse app                    open the window (it starts the node when none is running)
//   unbrowse start                  run the node without the window
//   unbrowse browser install|status|remove|fetch on|off   the browser add-on: get it, see it, take it away, or let the node fetch it
//   unbrowse update [channel …]     check for a newer release now; the node restarts into it once idle
//   unbrowse restart                restart the running node, into the newest release here
//   unbrowse <node command> …       the node's own commands (NODE_COMMANDS in programs.ts; `unbrowse help` lists them)
//   unbrowse skill [dir]            put the agent skill in dir (default ~/.claude/skills/unbrowse)
//   unbrowse where                  where the programs are
//   unbrowse <anything else>        unb: do, browse, search, call, logins, whoami, connect

import { spawn, spawnSync } from "node:child_process";
import { chmodSync, cpSync, existsSync, realpathSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { NODE_COMMANDS, appBundle, binDir, exe, platformPackage, programFor, skillDir } from "./programs.js";

const PROGRAMS = ["unbrowse-node", "unb", "agent-browser"];

/** What to say when the programs aren't here. */
function missing(what: string): string {
  return (
    `${what} comes in ${platformPackage()}, which isn't installed for this machine. ` +
    "Reinstall unbrowse on a supported machine (macOS, Linux or Windows on x64 or arm64 as released), or set UNBROWSE_BIN."
  );
}

function installSkill(to = join(homedir(), ".claude", "skills", "unbrowse")): string {
  const from = skillDir();
  if (!from) throw new Error("this package carries no skill");
  // Replaced whole: a file an earlier skill of this name left would read as part of this one.
  rmSync(to, { recursive: true, force: true });
  cpSync(from, to, { recursive: true });
  return to;
}

/** Opens the window, which starts the node itself when none is running. */
function openApp(): number {
  const app = appBundle();
  if (app) {
    makeRunnable(join(app, "Contents", "MacOS"), [...PROGRAMS, "unbrowse-window"]);
    const r = spawnSync("open", [app], { stdio: "inherit" });
    if (r.error) {
      console.error(`unbrowse: can't open ${app} (${r.error.message})`);
      return 1;
    }
    return r.status ?? 1;
  }
  const dir = binDir();
  const window = dir && join(dir, exe("unbrowse-window"));
  if (!dir || !window || !existsSync(window)) {
    console.error(`unbrowse: there's no Unbrowse app here. ${missing("The window")}`);
    return 1;
  }
  makeRunnable(dir, [...PROGRAMS, "unbrowse-window"]);
  // On its own: the window outlives this command, as an app opened from a launcher would.
  spawn(window, [], { detached: true, stdio: "ignore" }).unref();
  return 0;
}

/** A package manager may unpack the programs without their mode. */
function makeRunnable(dir: string, programs: string[]) {
  try {
    for (const p of programs) if (existsSync(join(dir, exe(p)))) chmodSync(join(dir, exe(p)), 0o755);
  } catch {
    // Read-only: they keep the mode they came with.
  }
}

function run(program: string, args: string[]): number {
  const dir = binDir();
  const path = dir ? join(dir, exe(program)) : program;
  if (dir) makeRunnable(dir, PROGRAMS);
  const r = spawnSync(path, args, { stdio: "inherit" });
  if (r.error) {
    console.error(`unbrowse: can't run ${program} (${r.error.message}). ${missing(program)}`);
    return 127;
  }
  return r.status ?? 1;
}

function main(args: string[]): number {
  switch (args[0]) {
    case undefined:
    case "help":
    case "--help":
    case "-h":
      console.log(
        "usage: unbrowse app | unbrowse start | unbrowse update [channel stable|canary|auto] | unbrowse restart\n" +
          "       unbrowse do <goal> [--url <page>] | unbrowse browse <command…> | unbrowse search [words]\n" +
          "       unbrowse call <id> [name=value …] | unbrowse logins | unbrowse whoami | unbrowse connect\n" +
          "       unbrowse skill [dir] | unbrowse where | unbrowse <node command> … (unbrowse-node's own: `unbrowse <command> --help`)\n" +
          `       node commands: ${[...NODE_COMMANDS].sort().join(", ")}\n` +
          "       unbrowse browser [status] | unbrowse browser install [--from <path>] | unbrowse browser remove [--chromium] | unbrowse browser fetch on|off\n" +
          "The node runs without a browser: search, call and whoami need none. Learning a page or browsing one needs it, and the\n" +
          "node fetches it then (unless `unbrowse browser fetch off`), or `unbrowse browser install` gets it now.",
      );
      return 0;
    case "where":
      console.log(binDir() ?? "on PATH");
      return 0;
    case "app":
      return openApp();
    case "skill":
      try {
        console.log(`the unbrowse skill is in ${installSkill(args[1])}`);
        return 0;
      } catch (e) {
        console.error(`unbrowse: can't put the skill there (${(e as Error).message})`);
        return 1;
      }
    case "postinstall":
      // A global install puts the skill where Claude Code reads skills, when Claude Code is here. It never fails the
      // install.
      try {
        if (process.env.npm_config_global === "true" && existsSync(join(homedir(), ".claude"))) installSkill();
      } catch {
        // `unbrowse skill` does it by hand.
      }
      return 0;
    default: {
      const { program, args: rest } = programFor(args);
      return run(program, rest);
    }
  }
}

/** The script this process runs, its links followed (npm links the command); `undefined` when there is none to follow. */
function runningScript(): string | undefined {
  try {
    return process.argv[1] ? realpathSync(process.argv[1]) : undefined;
  } catch {
    return undefined;
  }
}

// Run as the command, not when imported.
if (runningScript() === fileURLToPath(import.meta.url)) {
  process.exit(main(process.argv.slice(2)));
}
