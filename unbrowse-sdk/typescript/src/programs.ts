// Where this machine's Unbrowse programs are: the platform package beside this one (`@unbrowse/darwin-arm64`,
// `@unbrowse/linux-x64`, `@unbrowse/win32-x64`, …), on a Mac as Unbrowse.app with the node and `unb` beside the window in
// Contents/MacOS, elsewhere in its `bin`. Node.js only: the `unbrowse` command and `Unbrowse.start` both find them here.

import { existsSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { env } from "./http.js";

const here = dirname(fileURLToPath(import.meta.url));

/** The commands `unbrowse` hands to `unbrowse-node`, the node's own; every other one goes to `unb`. */
export const NODE_COMMANDS: ReadonlySet<string> = new Set([
  "agent", "auto-stake", "bounty", "browser", "chain", "domain", "earnings", "max-fetch", "money", "network", "nodes", "passkey", "reports", "restart", "session", "share", "sign-in", "telemetry", "terms", "update",
  "vault", "wallet",
]);

/** Which program a command goes to, and with what: `start` runs the node itself, a node command the node, else `unb`. */
export function programFor(args: string[]): { program: string; args: string[] } {
  if (args[0] === "start") return { program: "unbrowse-node", args: args.slice(1) };
  if (args[0] !== undefined && NODE_COMMANDS.has(args[0])) return { program: "unbrowse-node", args };
  return { program: "unb", args };
}

/** A program's file name here: Windows' end in .exe. */
export function exe(program: string, platform = process.platform): string {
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

/**
 * The Unbrowse app, on a Mac: `UNBROWSE_APP`, else the one the platform package brings, else one installed in
 * Applications. `undefined` when there is none.
 */
export function appBundle(): string | undefined {
  const named = env("UNBROWSE_APP");
  if (!named && process.platform !== "darwin") return undefined;
  const pkg = platformDir();
  const places = named ? [named] : [pkg && join(pkg, "Unbrowse.app"), "/Applications/Unbrowse.app", join(homedir(), "Applications", "Unbrowse.app")];
  return places.filter((a): a is string => !!a).find((a) => existsSync(join(a, "Contents", "MacOS", "unbrowse-window")));
}

/**
 * Where the programs are: `UNBROWSE_BIN`, else inside the Unbrowse app (the platform package's, else an installed one),
 * else the platform package's `bin`. `undefined` when none has them, and the programs are then looked up on PATH.
 */
export function binDir(): string | undefined {
  const named = env("UNBROWSE_BIN");
  if (named) return named;
  const app = appBundle();
  const pkg = platformDir();
  return [app && join(app, "Contents", "MacOS"), pkg && join(pkg, "bin")]
    .filter((d): d is string => !!d)
    .find((d) => existsSync(join(d, exe("unbrowse-node"))));
}

/** The skill the package carries, else the one in the repository this runs from. */
export function skillDir(): string | undefined {
  return [join(here, "..", "skill"), join(here, "..", "..", "..", "skills", "unbrowse")].find((d) =>
    existsSync(join(d, "SKILL.md")),
  );
}

/** The `unbrowse-node` program on this machine: `program` when it is there, else the one in `binDir()`. */
export function nodeProgram(program?: string): string | undefined {
  const dir = binDir();
  return [program, dir && join(dir, exe("unbrowse-node"))].find((p): p is string => !!p && existsSync(p));
}
