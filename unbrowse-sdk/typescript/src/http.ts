// The one way this package talks to the node: a request over `fetch`, its answer read as JSON, and a failure turned
// into the `UnbrowseError` that names it (errors.ts).

import { codeForStatus, errorFor, isClassCode } from "./errors.js";

/** The port the node listens on when nothing says otherwise. */
export const DEFAULT_PORT = 7788;
/**
 * Where a client sends when neither `baseUrl` nor `UNBROWSE_NODE` says. It can't read the node's settings (a page has
 * no files), so a node on another `api_port` is reached with `nodeAddress()` from `unbrowse/local`, or `UNBROWSE_NODE`.
 */
export const DEFAULT_NODE = `http://127.0.0.1:${DEFAULT_PORT}`;

/** Where each client reads its token when none is given. */
export const AGENT_TOKEN_ENV = "UNBROWSE_AGENT_TOKEN";
export const OWNER_TOKEN_ENV = "UNBROWSE_OWNER_TOKEN";

/** How long one request waits by default: `do` may walk a page, and a call may heal by walking it again. */
export const DEFAULT_TIMEOUT_MS = 330_000;

/**
 * An environment variable, where there is an environment (Node.js, Bun, Deno; not a page). Set but empty reads as
 * unset, the one rule every module here follows: the page's own origin is only ever asked for as `baseUrl: ""`.
 */
export function env(name: string): string | undefined {
  return (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env?.[name] || undefined;
}

/** Where a client sends, and with what. */
export type Transport = {
  baseUrl: string;
  /**
   * Sent as a Bearer token: a string, or a function read for each request (the owner's token, which the node writes
   * anew every start). Absent: sent without one (a proxy in front of the node adds it).
   */
  token?: TokenSource;
  timeoutMs: number;
  fetch: typeof globalThis.fetch;
};

/** What a client is given to reach the node: each part defaults from the environment, then from this package. */
export type TransportOptions = { baseUrl?: string; token?: TokenSource; timeoutMs?: number; fetch?: typeof globalThis.fetch };

/** A token, or where to read it when a request goes out. */
export type TokenSource = string | (() => string | undefined);

/** The token a request carries now. */
export function tokenOf(t: Transport): string | undefined {
  return typeof t.token === "function" ? t.token() : t.token;
}

export function trimBase(url: string): string {
  return url.replace(/\/+$/, "");
}

/**
 * A client's transport: its options, else `UNBROWSE_NODE` and the token in `tokenEnv`, else the defaults. Every
 * transport is made here, so every token is checked for where it goes.
 */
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

/** The transport pointed at another address (and token, when one is given), checked as `transportFor` checks one. */
export function retarget(t: Transport, baseUrl: string, token?: TokenSource): Transport {
  const next: Transport = { ...t, baseUrl: trimBase(baseUrl), token: token ?? t.token };
  warnIfCleartext(next);
  return next;
}

const LOOPBACK = /^(localhost|127(\.\d{1,3}){3}|\[::1\])$/i;
/** The hosts already warned of: once per host for the process, as Node's own warnings are. */
const warned = new Set<string>();

/** @internal Forgets the hosts warned of, so a test can see a warning again. */
export function resetCleartextWarnings(): void {
  warned.clear();
}

/**
 * A token is the key to the node: sent over plain http to another machine, anyone on the way reads it. That still
 * works (a node on the local network), so it is said once per host as a process warning, never refused.
 */
function warnIfCleartext(t: Transport): void {
  if (!tokenOf(t) || !t.baseUrl) return;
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
 * events). The node answers every request it takes with JSON, so an answer that isn't (an empty one, a proxy's page)
 * fails, as `bad_response`.
 */
export async function send<T = unknown>(t: Transport, method: "GET" | "POST", path: string, opts: SendOptions = {}): Promise<T> {
  const { res, failed } = await exchange(t, method, path, opts);
  const text = await res.text().catch((e: unknown) => Promise.reject(failed(e)));
  const parsed = parse(text);
  if (!res.ok) throw refusal(res, text, parsed);
  if (parsed === NOT_JSON || parsed === undefined) {
    throw errorFor(`the node answered something that isn't JSON: ${text.slice(0, 200) || "nothing"}`, res.status, "bad_response", text);
  }
  return parsed as T;
}

/** One request to the node, answering the response itself when the node took it (a stream of events). */
export async function sendRaw(t: Transport, method: "GET" | "POST", path: string, opts: SendOptions = {}): Promise<Response> {
  const { res } = await exchange(t, method, path, opts);
  if (res.ok) return res;
  const text = await res.text();
  throw refusal(res, text, parse(text));
}

/** One request to the node, answering its body as bytes (a picture); a body that stops coming fails as a request does. */
export async function sendForBlob(t: Transport, method: "GET" | "POST", path: string, opts: SendOptions = {}): Promise<Blob> {
  const { res, failed } = await exchange(t, method, path, opts);
  if (!res.ok) {
    const text = await res.text();
    throw refusal(res, text, parse(text));
  }
  return res.blob().catch((e: unknown) => Promise.reject(failed(e)));
}

/**
 * Sends the request: its response, and how a failure while it goes (or while its body is read, which the same
 * timeout governs) is named: the caller's own abort as itself, else `timeout` or `unreachable`.
 */
async function exchange(t: Transport, method: "GET" | "POST", path: string, opts: SendOptions): Promise<{ res: Response; failed: (e: unknown) => unknown }> {
  const limit = opts.timeoutMs ?? t.timeoutMs;
  const timeout = limit > 0 ? AbortSignal.timeout(limit) : undefined;
  const signals = [opts.signal, timeout].filter((s): s is AbortSignal => !!s);
  const failed = (e: unknown): unknown => {
    if (opts.signal?.aborted) return e;
    if (timeout?.aborted) return errorFor(`the node didn't answer within ${limit} ms`, 0, "timeout", undefined, { cause: e });
    return errorFor(`couldn't reach the node at ${t.baseUrl || "this page's origin"}: is the Unbrowse app running? (${(e as Error).message})`, 0, "unreachable", undefined, { cause: e });
  };
  try {
    const res = await t.fetch(`${t.baseUrl}${path}`, {
      method,
      headers: headersFor(t, opts),
      body: opts.body === undefined ? undefined : JSON.stringify(opts.body),
      signal: signals.length > 1 ? AbortSignal.any(signals) : signals[0],
    });
    return { res, failed };
  } catch (e) {
    throw failed(e);
  }
}

/** The `Authorization` a request carries: the token as a Bearer, or none without one. */
export function authHeader(t: Transport): string | undefined {
  const token = tokenOf(t);
  return token ? `Bearer ${token}` : undefined;
}

/** The token, and what the body is and what the answer may be, when there are such. */
function headersFor(t: Transport, opts: SendOptions): Record<string, string> {
  const h: Record<string, string> = {};
  const auth = authHeader(t);
  if (auth) h.authorization = auth;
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
  const body = typeof parsed === "object" && parsed !== null ? (parsed as { error?: unknown; code?: unknown }) : {};
  const why = typeof body.error === "string" ? body.error : text || res.statusText;
  // A code the node names (`browser_missing`) says more than the status; a node from before codes names none.
  const code = isClassCode(body.code) ? body.code : codeForStatus(res.status);
  return errorFor(why, res.status, code, parsed === NOT_JSON || parsed === undefined ? text : parsed);
}
