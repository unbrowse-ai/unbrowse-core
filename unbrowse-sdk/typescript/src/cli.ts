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
//   unbrowse agent|vault|wallet|passkey|session|share|sign-in|telemetry|max-fetch|auto-stake|bounty …   the node's own commands
//   unbrowse skill [dir]            put the agent skill in dir (default ~/.claude/skills/unbrowse)
//   unbrowse where                  where the programs are
//   unbrowse mcp [--agent <n|first>] the node's MCP server over stdio, for an agent's config: each request signed with
//                                   the token of the agent named (read from the node's keystore), else UNBROWSE_AGENT_TOKEN
//   unbrowse <anything else>        unb: do, browse, search, call, logins, whoami, connect

import { spawn, spawnSync } from "node:child_process";
import { chmodSync, cpSync, existsSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { bridge } from "./mcp.js";

const here = dirname(fileURLToPath(import.meta.url));
const PROGRAMS = ["unbrowse-node", "unb", "agent-browser"];
const NODE_COMMANDS = new Set([
  "agent", "auto-stake", "browser", "chain", "bounty", "domain", "earnings", "max-fetch", "money", "nodes", "passkey", "reports", "session", "network", "restart", "share", "sign-in", "telemetry", "terms", "update",
  "vault", "wallet",
]);

/** A program's file name here: Windows' end in .exe. */
function exe(program: string, platform = process.platform): string {
  return platform === "win32" ? `${program}.exe` : program;
}

/** The platform package's name for this machine. */
export function platformPackage(platform = process.platform, arch = process.arch): string {
  return `@unbrowse/${platform}-${arch}`;
}

/** The platform package's folder, when it is installed for this machine. */
function platformDir(): string | undefined {
  try {
    return dirname(createRequire(import.meta.url).resolve(`${platformPackage()}/package.json`));
  } catch {
    return undefined;
  }
}

/** An app's version from its Info.plist (`CFBundleShortVersionString`), as numbers; empty when it has none. */
export function appVersion(app: string): number[] {
  try {
    const plist = readFileSync(join(app, "Contents", "Info.plist"), "utf8");
    const m = plist.match(/<key>CFBundleShortVersionString<\/key>\s*<string>([^<]*)<\/string>/);
    return m ? (m[1].match(/\d+/g) ?? []).slice(0, 3).map(Number) : [];
  } catch {
    return [];
  }
}

/**
 * Of the apps that exist, the newest by version; the earlier one on a tie. An app the platform package brought can
 * be older than one the owner installed or updated in Applications, and running the older one's programs against the
 * newer running node fails (its node tries to start a second node on the same port).
 */
export function newestApp(places: string[]): string | undefined {
  const apps = places.filter((a) => existsSync(join(a, "Contents", "MacOS", "unbrowse-window")));
  const cmp = (a: number[], b: number[]) => {
    for (let i = 0; i < Math.max(a.length, b.length); i++) if ((a[i] ?? 0) !== (b[i] ?? 0)) return (a[i] ?? 0) - (b[i] ?? 0);
    return 0;
  };
  let best: string | undefined;
  for (const a of apps) if (best === undefined || cmp(appVersion(a), appVersion(best)) > 0) best = a;
  return best;
}

/**
 * The Unbrowse app, on a Mac: `UNBROWSE_APP`, else the newest of the one the platform package brings and those
 * installed in Applications. `undefined` when there is none.
 */
export function appBundle(): string | undefined {
  const env = process.env.UNBROWSE_APP;
  if (!env && process.platform !== "darwin") return undefined;
  if (env) return newestApp([env]);
  const pkg = platformDir();
  const places = [pkg && join(pkg, "Unbrowse.app"), "/Applications/Unbrowse.app", join(homedir(), "Applications", "Unbrowse.app")];
  return newestApp(places.filter((a): a is string => !!a));
}

/**
 * Where the programs are: `UNBROWSE_BIN`, else inside the Unbrowse app (the platform package's, else an installed one),
 * else the platform package's `bin`. `undefined` when none has them, and the programs are then looked up on PATH.
 */
export function binDir(): string | undefined {
  const env = process.env.UNBROWSE_BIN;
  if (env) return env;
  const app = appBundle();
  const pkg = platformDir();
  return [app && join(app, "Contents", "MacOS"), pkg && join(pkg, "bin")]
    .filter((d): d is string => !!d)
    .find((d) => existsSync(join(d, exe("unbrowse-node"))));
}

/** What to say when the programs aren't here. */
function missing(what: string): string {
  return (
    `${what} comes in ${platformPackage()}, which isn't installed for this machine. ` +
    "Reinstall unbrowse on a supported machine (macOS, Linux or Windows on x64 or arm64 as released), or set UNBROWSE_BIN."
  );
}

/** The skill the package carries, else the one in the repository this runs from. */
export function skillDir(): string | undefined {
  return [join(here, "..", "skill"), join(here, "..", "..", "..", "skills", "unbrowse")].find((d) =>
    existsSync(join(d, "SKILL.md")),
  );
}

/** Which program a command goes to, and with what. */
export function route(args: string[]): { program: string; args: string[] } {
  if (args[0] === "start") return { program: "unbrowse-node", args: args.slice(1) };
  if (NODE_COMMANDS.has(args[0])) return { program: "unbrowse-node", args };
  return { program: "unb", args };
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
          "       unbrowse mcp [--agent <n|first>] (the node's MCP server over stdio, for an agent's MCP config)\n" +
          "       unbrowse agent new | unbrowse vault … | unbrowse session … | unbrowse passkey … | unbrowse wallet … | unbrowse skill [dir] | unbrowse where\n" +
          "       unbrowse share used|all|off|status | unbrowse share route <id> on|off | unbrowse sign-in [--wallet <address>]\n" +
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
      console.log(`the unbrowse skill is in ${installSkill(args[1])}`);
      return 0;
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
      const { program, args: rest } = route(args);
      return run(program, rest);
    }
  }
}

// Run as the command (npm links it, so the path is followed), not when imported.
if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  if (args[0] === "mcp" && args.includes("--agent")) {
    // An agent named, not its token: `unb mcp --agent` reads the token from the node's keystore as it starts.
    process.exit(run("unb", args));
  } else if (args[0] === "mcp") {
    // Runs until the agent closes its end.
    bridge().then(
      () => process.exit(0),
      (e) => {
        console.error(`unbrowse mcp: ${(e as Error).message}`);
        process.exit(1);
      },
    );
  } else {
    process.exit(main(args));
  }
}
