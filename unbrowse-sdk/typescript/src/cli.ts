#!/usr/bin/env node
// `unbrowse`: the one command the package installs. It runs the node and fronts its programs, which come in the
// platform package beside this one (`@unbrowse/darwin-arm64`): the node, `unb` and the browser, kept together because
// each looks for the next beside itself.
//
//   unbrowse start                  run the node
//   unbrowse agent|vault|wallet …   the node's own commands
//   unbrowse skill [dir]            put the agent skill in dir (default ~/.claude/skills/unbrowse)
//   unbrowse where                  where the programs are
//   unbrowse <anything else>        unb: do, browse, search, call, logins, whoami, connect

import { spawnSync } from "node:child_process";
import { chmodSync, cpSync, existsSync, realpathSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const PROGRAMS = ["unbrowse-node", "unb", "agent-browser"];
const NODE_COMMANDS = new Set(["agent", "vault", "wallet"]);

/** The platform package's name for this machine. */
export function platformPackage(platform = process.platform, arch = process.arch): string {
  return `@unbrowse/${platform}-${arch}`;
}

/**
 * Where the programs are: `UNBROWSE_BIN`, else the platform package, else the Unbrowse app. `undefined` when none has
 * them, and the programs are then looked up on PATH.
 */
export function binDir(): string | undefined {
  const holds = (dir: string) => existsSync(join(dir, "unbrowse-node"));
  const env = process.env.UNBROWSE_BIN;
  if (env) return env;
  try {
    const pkg = createRequire(import.meta.url).resolve(`${platformPackage()}/package.json`);
    const dir = join(dirname(pkg), "bin");
    if (holds(dir)) return dir;
  } catch {
    // Not installed for this machine.
  }
  const app = "/Applications/Unbrowse.app/Contents/MacOS";
  return holds(app) ? app : undefined;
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

function run(program: string, args: string[]): number {
  const dir = binDir();
  const path = dir ? join(dir, program) : program;
  if (dir) {
    // A package manager may unpack the programs without their mode.
    try {
      for (const p of PROGRAMS) if (existsSync(join(dir, p))) chmodSync(join(dir, p), 0o755);
    } catch {
      // Read-only: they keep the mode they came with.
    }
  }
  const r = spawnSync(path, args, { stdio: "inherit" });
  if (r.error) {
    console.error(
      `unbrowse: can't run ${program} (${r.error.message}). This package brings it for ${platformPackage("darwin", "arm64")}; ` +
        "elsewhere, install the Unbrowse app or set UNBROWSE_BIN.",
    );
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
        "usage: unbrowse start | unbrowse do <goal> [--url <page>] | unbrowse browse <command…> | unbrowse search [words]\n" +
          "       unbrowse call <id> [name=value …] | unbrowse logins | unbrowse whoami | unbrowse connect\n" +
          "       unbrowse agent new | unbrowse vault … | unbrowse wallet … | unbrowse skill [dir] | unbrowse where",
      );
      return 0;
    case "where":
      console.log(binDir() ?? "on PATH");
      return 0;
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
  process.exit(main(process.argv.slice(2)));
}
