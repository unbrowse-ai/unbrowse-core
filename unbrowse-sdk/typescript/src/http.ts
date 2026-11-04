// The one way this package talks to the node: a request over `fetch`, its answer read as JSON, and a failure turned
// into the `UnbrowseError` that names it (errors.ts).

import { codeForStatus, errorFor, isClassCode } from "./errors.js";

/** The port the node listens on when nothing says otherwise. */
export const DEFAULT_PORT = 7788;
export const DEFAULT_NODE = `http://127.0.0.1:${DEFAULT_PORT}`;

/** How long one request waits by default: `do` may walk a page, and a call may heal by walking it again. */
export const DEFAULT_TIMEOUT_MS = 330_000;

export function env(name: string): string | undefined {
  return (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env?.[name];
}

/** Where a client sends, and with what. */
export type Transport = {
  baseUrl: string;
  /** Sent as a Bearer token. Absent: sent without one (a proxy in front of the node adds it). */
  token?: string;
  timeoutMs: number;
  fetch: typeof globalThis.fetch;
};

/** What a client is given to reach the node: each part defaults from the environment, then from this package. */
export type TransportOptions = { baseUrl?: string; token?: string; timeoutMs?: number; fetch?: typeof globalThis.fetch };

export function trimBase(url: string): string {
  return url.replace(/\/+$/, "");
}

/** A client's transport: its options, else `UNBROWSE_NODE` and the token in `tokenEnv`, else the defaults. */
export function transportFor(opts: TransportOptions, tokenEnv: string): Transport {
  const t: Transport = {
    baseUrl: trimBase(opts.baseUrl ?? env("UNBROWSE_NODE") ?? DEFAULT_NODE),
    token: opts.token ?? env(tokenEnv),
    timeoutMs: opts.timeoutMs ?? DEFAULT_TIMEOUT_MS,
    fetch: opts.fetch ?? globalThis.fetch.bind(globalThis),
  };
  warnIfCleartext(t);
  return t;
}

const LOOPBACK = /^(localhost|127(\.\d{1,3}){3}|\[::1\])$/i;
const warned = new Set<string>();

/**
 * A token is the key to the node: sent over plain http to another machine, anyone on the way reads it. That still
 * works (a node on the local network), so it is said once per host as a process warning, never refused.
 */
function warnIfCleartext(t: Transport): void {
  if (!t.token || !t.baseUrl) return;
  let url: URL;
  try {
    url = new URL(t.baseUrl);
  } catch {
    return;
  }
  if (url.protocol !== "http:" || LOOPBACK.test(url.hostname) || warned.has(url.host)) return;
  warned.add(url.host);
  const emit = (globalThis as { process?: { emitWarning?: (warning: string, opts: { code: string }) => void } }).process?.emitWarning;
  emit?.(`unbrowse: the token goes in the clear to ${url.host} over http; use https, or reach the node on this machine`, { code: "UNBROWSE_CLEARTEXT_TOKEN" });
}

export type SendOptions = { body?: unknown; signal?: AbortSignal; accept?: string; timeoutMs?: number };

/**
 * One request to the node, answering its JSON. `timeoutMs` 0 waits as long as the caller's signal lets it (a stream of
 * events). An answer with no body is `undefined`; one that isn't JSON fails, as `bad_response`.
 */
export async function send<T = unknown>(t: Transport, method: "GET" | "POST", path: string, opts: SendOptions = {}): Promise<T> {
  const res = await exchange(t, method, path, opts);
  const text = await res.text();
  const parsed = parse(text);
  if (!res.ok) throw refusal(res, text, parsed);
  if (parsed === NOT_JSON) throw errorFor(`the node answered something that isn't JSON: ${text.slice(0, 200)}`, res.status, "bad_response", text);
  return parsed as T;
}

/** One request to the node, answering the response itself when the node took it (a picture, a stream of events). */
export async function sendRaw(t: Transport, method: "GET" | "POST", path: string, opts: SendOptions = {}): Promise<Response> {
  const res = await exchange(t, method, path, opts);
  if (res.ok) return res;
  const text = await res.text();
  throw refusal(res, text, parse(text));
}

async function exchange(t: Transport, method: "GET" | "POST", path: string, opts: SendOptions): Promise<Response> {
  const limit = opts.timeoutMs ?? t.timeoutMs;
  const timeout = limit > 0 ? AbortSignal.timeout(limit) : undefined;
  const signals = [opts.signal, timeout].filter((s): s is AbortSignal => !!s);
  try {
    return await t.fetch(`${t.baseUrl}${path}`, {
      method,
      headers: headersFor(t, opts),
      body: opts.body === undefined ? undefined : JSON.stringify(opts.body),
      signal: signals.length > 1 ? AbortSignal.any(signals) : signals[0],
    });
  } catch (e) {
    if (opts.signal?.aborted) throw e;
    if (timeout?.aborted) throw errorFor(`the node didn't answer within ${limit} ms`, 0, "timeout");
    throw errorFor(`couldn't reach the node at ${t.baseUrl || "this page's origin"}: is the Unbrowse app running? (${(e as Error).message})`, 0, "unreachable");
  }
}

/** The token, and what the body is and what the answer may be, when there are such. */
function headersFor(t: Transport, opts: SendOptions): Record<string, string> {
  const h: Record<string, string> = {};
  if (t.token) h.authorization = `Bearer ${t.token}`;
  if (opts.body !== undefined) h["content-type"] = "application/json";
  if (opts.accept) h.accept = opts.accept;
  return h;
}

const NOT_JSON = Symbol("not JSON");

function parse(text: string): unknown {
  if (!text) return undefined;
  try {
    return JSON.parse(text);
  } catch {
    return NOT_JSON;
  }
}

/** The error a refused request throws: the node's reason, and the code it names or its status stands for. */
function refusal(res: Response, text: string, parsed: unknown): Error {
  const said = typeof parsed === "object" && parsed !== null ? (parsed as { error?: unknown; code?: unknown }) : {};
  const why = typeof said.error === "string" ? said.error : text || res.statusText;
  // A code the node names (`browser_missing`) says more than the status; a node from before codes names none.
  const code = isClassCode(said.code) ? said.code : codeForStatus(res.status);
  return errorFor(why, res.status, code, parsed === NOT_JSON || parsed === undefined ? text : parsed);
}
