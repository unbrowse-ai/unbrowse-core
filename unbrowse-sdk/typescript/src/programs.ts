// Node.js only: where the programs the package brings are on this machine. They come in the platform package beside
// this one (`@unbrowse/darwin-arm64`, `@unbrowse/linux-x64`, `@unbrowse/win32-x64`, …): on a Mac as Unbrowse.app, the
// window with the node and `unb` beside it in Contents/MacOS; elsewhere the same programs in `bin`. The `unbrowse`
// command (cli.ts) runs them, and `Unbrowse.start` (start.ts) starts the node from here.

import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import { dirname, join } from "node:path";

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

/** -1, 0 or 1 as version `a` is older than, the same as or newer than `b`; a missing part counts as 0. */
function compareVersions(a: number[], b: number[]): number {
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const d = (a[i] ?? 0) - (b[i] ?? 0);
    if (d !== 0) return Math.sign(d);
  }
  return 0;
}

/**
 * Of the apps that exist, the newest by version; the earlier one on a tie. An app the platform package brought can
 * be older than one the owner installed or updated in Applications, and running the older one's programs against the
 * newer running node fails (its node tries to start a second node on the same port).
 */
export function newestApp(places: string[]): string | undefined {
  let best: string | undefined;
  for (const a of places) {
    if (!existsSync(join(a, "Contents", "MacOS", "unbrowse-window"))) continue;
    if (best === undefined || compareVersions(appVersion(a), appVersion(best)) > 0) best = a;
  }
  return best;
}

/**
 * The Unbrowse app, on a Mac: `UNBROWSE_APP`, else the newest of the one the platform package brings and those
 * installed in Applications. `undefined` when there is none.
 */
export function appBundle(): string | undefined {
  const named = process.env.UNBROWSE_APP;
  if (named) return newestApp([named]);
  if (process.platform !== "darwin") return undefined;
  const pkg = platformDir();
  const places = [pkg && join(pkg, "Unbrowse.app"), "/Applications/Unbrowse.app", join(homedir(), "Applications", "Unbrowse.app")];
  return newestApp(places.filter((a): a is string => !!a));
}

/**
 * Where the programs are: `UNBROWSE_BIN`, else inside the Unbrowse app (the platform package's, else an installed one),
 * else the platform package's `bin`. `undefined` when none has them, and the programs are then looked up on PATH.
 */
export function binDir(): string | undefined {
  const named = process.env.UNBROWSE_BIN;
  if (named) return named;
  const app = appBundle();
  const pkg = platformDir();
  return [app && join(app, "Contents", "MacOS"), pkg && join(pkg, "bin")]
    .filter((d): d is string => !!d)
    .find((d) => existsSync(join(d, exe("unbrowse-node"))));
}

/**
 * The `unbrowse-node` program to start: `program` when one is named (and `undefined` when it isn't there, rather than
 * another in its place), else the one in `binDir()`.
 */
export function nodeProgram(program?: string): string | undefined {
  if (program !== undefined) return existsSync(program) ? program : undefined;
  const dir = binDir();
  const found = dir && join(dir, exe("unbrowse-node"));
  return found && existsSync(found) ? found : undefined;
}
