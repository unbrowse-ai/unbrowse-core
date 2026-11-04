// Node.js only (`unbrowse/local`): where the node on this machine keeps what its owner reads. A page in a
// browser can't read these files; it reaches the node through a proxy that does (see app/ui's vite.config.ts).

import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { errorFor } from "./errors.js";
import { DEFAULT_PORT, env } from "./http.js";

/** The node's own directory: `UNBROWSE_HOME`, else `~/.unbrowse`. */
export function nodeHome(): string {
  return env("UNBROWSE_HOME") ?? join(homedir(), ".unbrowse");
}

/** Whether `e` says the file isn't there. */
function isMissing(e: unknown): boolean {
  return (e as { code?: unknown } | null)?.code === "ENOENT";
}

/**
 * The owner's token, read fresh: the node writes a new one (mode 0600) every time it starts, so a token read once goes
 * stale on the next restart. `undefined` when the node has never run here; a token that is there but can't be read
 * (another user's) throws an `AuthenticationError` (status 0) saying so, with the read's own error as its `cause`.
 */
export function ownerToken(home = nodeHome()): string | undefined {
  const at = join(home, "owner.token");
  try {
    return readFileSync(at, "utf8").trim() || undefined;
  } catch (e) {
    if (isMissing(e)) return undefined;
    throw errorFor(`can't read the owner's token at ${at}: ${(e as Error).message}`, 0, "unauthorized", undefined, { cause: e });
  }
}

/**
 * The node's port: `UNBROWSE_PORT`, else `api_port` in its settings, else 7788. Settings that are missing or don't read
 * give 7788, as they give the node itself: it reads such a file as its defaults, so it listens there too.
 */
export function nodePort(home = nodeHome()): number {
  const named = Number(env("UNBROWSE_PORT"));
  if (isPort(named)) return named;
  let settings: unknown;
  try {
    settings = JSON.parse(readFileSync(join(home, "settings.json"), "utf8"));
  } catch {
    return DEFAULT_PORT;
  }
  const port = (settings as { api_port?: unknown } | null)?.api_port;
  return isPort(port) ? port : DEFAULT_PORT;
}

/** The highest TCP port there is. */
const LAST_PORT = 65_535;

function isPort(n: unknown): n is number {
  return Number.isInteger(n) && (n as number) > 0 && (n as number) <= LAST_PORT;
}

/** The node's address on this machine: `UNBROWSE_NODE`, else 127.0.0.1 on its port. */
export function nodeAddress(home = nodeHome()): string {
  return env("UNBROWSE_NODE") ?? `http://127.0.0.1:${nodePort(home)}`;
}
