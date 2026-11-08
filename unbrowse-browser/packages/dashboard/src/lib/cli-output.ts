/**
 * What a command printed, read for the panels. `/api/exec` runs the CLI with
 * `--json`, which prints the daemon's whole response: `{success, data, error}`.
 * The answer is inside `data`, so a panel reading the top level finds nothing.
 */
import { type ExecResult, execCommand } from "./exec";

export interface CookieEntry {
  name: string;
  value: string;
  domain?: string;
  path?: string;
  expires?: number;
  httpOnly?: boolean;
  secure?: boolean;
  sameSite?: string;
}

export interface StorageEntry {
  key: string;
  value: string;
}

export type CliRead<T> = { ok: true; value: T } | { ok: false; error: string };

type CliResponse = { success?: unknown; data?: unknown; error?: unknown } | null;

/**
 * A finished command's `data`, or why it failed. The daemon's own error comes
 * first: with `--json` the reason is in stdout, and stderr carries only what
 * the CLI or the dashboard server said around it.
 */
export function readCli(res: ExecResult): CliRead<unknown> {
  if (!res.stdout) return { ok: false, error: res.stderr || "The command printed nothing" };
  let response: CliResponse;
  try {
    response = JSON.parse(res.stdout);
  } catch {
    return { ok: false, error: res.stderr || "The command's output could not be read" };
  }
  if (!res.success || !response || response.success !== true) {
    const why = typeof response?.error === "string" ? response.error : res.stderr;
    return { ok: false, error: why || "The command failed" };
  }
  return { ok: true, value: response.data };
}

export async function runCli(args: string[]): Promise<CliRead<unknown>> {
  return readCli(await execCommand(args));
}

/** A panel never shows "No cookies" for a store it could not read. */
function readObject(res: ExecResult): CliRead<Record<string, unknown>> {
  const data = readCli(res);
  if (!data.ok) return data;
  if (data.value === null || typeof data.value !== "object") {
    return { ok: false, error: "The command's output could not be read" };
  }
  return { ok: true, value: data.value as Record<string, unknown> };
}

export function readCookies(res: ExecResult): CliRead<CookieEntry[]> {
  const data = readObject(res);
  if (!data.ok) return data;
  const cookies = data.value.cookies;
  return { ok: true, value: Array.isArray(cookies) ? (cookies as CookieEntry[]) : [] };
}

/** `storage local` answers `{data: {<key>: <value>}}`: every name in it is the page's own. */
export function readStorage(res: ExecResult): CliRead<StorageEntry[]> {
  const data = readObject(res);
  if (!data.ok) return data;
  const store = data.value.data;
  if (store === null || typeof store !== "object") return { ok: true, value: [] };
  return {
    ok: true,
    value: Object.entries(store).map(([key, value]) => ({ key, value: String(value) })),
  };
}

/**
 * Hands out a ticket per request; only the newest ticket is still current. A
 * read carries no id of its own, so without this the answer for the session or
 * tab just left can land after the one asked for and take its place.
 */
export function latestOnly(): () => () => boolean {
  let newest = 0;
  return () => {
    const mine = ++newest;
    return () => mine === newest;
  };
}
