import { DEFAULT_PORT, ERRORS, type BrowserState } from "./generated.js";

export const DEFAULT_NODE = `http://127.0.0.1:${DEFAULT_PORT}`;

/**
 * Why a request failed. `code` is read from the HTTP status, since the node answers `{ "error": "<why>" }`, or from the
 * code its body names. Each code, its status, its class and what it means are the node's: `ERRORS` (agent-api.json).
 */
export class UnbrowseError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly code: string,
    readonly body?: unknown,
  ) {
    super(message);
    // Each subclass is named for itself: `AuthenticationError`, `NotFoundError`, ...
    this.name = new.target.name;
  }
}

/*
 * One class per way a request fails, all `UnbrowseError`s, so a caller catches what it can handle and lets the rest
 * through: `catch (e) { if (e instanceof AuthenticationError) ... }`. Each keeps the node's `code` and `status`.
 */

/** 400: a call the node couldn't run with these inputs; an owner command that failed. */
export class BadRequestError extends UnbrowseError {}
/** 401: no token, or a key that is unknown, revoked or expired; on `/owner`, not the token the running node holds. */
export class AuthenticationError extends UnbrowseError {}
/** 402: a paid route this key isn't authorised for, past its cap, or over the owner's per-fetch maximum. */
export class PaymentRequiredError extends UnbrowseError {}
/** 403: the owner declined (or didn't answer in five minutes), or turned learning off. */
export class PermissionDeniedError extends UnbrowseError {}
/** 404: no such route, owner command or walk picture; or nothing does the goal yet and no `url` was given. */
export class NotFoundError extends UnbrowseError {}
/** 409: routes on more than one site do the goal: give `url` to say which. */
export class ConflictError extends UnbrowseError {}
/** 422: the browser or the learner couldn't do it; `message` says why. */
export class UnprocessableEntityError extends UnbrowseError {}
/**
 * 422 with the node's code `browser_missing`: what was asked needs the node's browser (to learn a page, or to drive one by
 * hand), and the node lacks it or the call said `browser: "never"`. Everything else works without it: search, calls of
 * routes the node holds or fetches, whoami. `install` says how to get it (`unbrowse browser install`); `fetches` is
 * whether the node fetches it by itself when a goal needs it. Also an `UnprocessableEntityError`, which is what code
 * written before the browser was optional catches.
 */
export class BrowserMissingError extends UnprocessableEntityError {
  /** The browser as the node saw it: `missing`, `installing` (fetching it now: try again in a minute) or `present`. */
  get browser(): BrowserState {
    const b = (this.body as { browser?: unknown } | undefined)?.browser;
    return b === "present" || b === "installing" ? b : "missing";
  }
  /** The parts missing: `program` (the browser program, for driving a page) and `chromium` (for any page). */
  get missing(): string[] {
    const m = (this.body as { missing?: unknown } | undefined)?.missing;
    return Array.isArray(m) ? m.map(String) : [];
  }
  /** How to get it, on the node's machine. */
  get install(): string {
    const i = (this.body as { install?: unknown } | undefined)?.install;
    return typeof i === "string" ? i : "unbrowse browser install";
  }
  /** Whether the node fetches the browser itself the first time a goal needs it. */
  get fetches(): boolean {
    return (this.body as { fetch?: unknown } | undefined)?.fetch === true;
  }
}
/** 503: the node is paused by its owner, or waiting for Keychain access. */
export class NodeUnavailableError extends UnbrowseError {}
/** Status 0: the node isn't running, or nothing answers at its address. */
export class NodeConnectionError extends UnbrowseError {}
/** Status 0: the node didn't answer in time. Also a `NodeConnectionError`. */
export class NodeTimeoutError extends NodeConnectionError {}

/** The classes by their names in `ERRORS`. */
const BY_NAME: Record<string, typeof UnbrowseError> = {
  BadRequestError,
  AuthenticationError,
  PaymentRequiredError,
  PermissionDeniedError,
  NotFoundError,
  ConflictError,
  UnprocessableEntityError,
  BrowserMissingError,
  NodeUnavailableError,
  NodeConnectionError,
  NodeTimeoutError,
};

const CLASSES: Record<string, typeof UnbrowseError> = Object.fromEntries(ERRORS.filter((e) => e.class).map((e) => [e.code, BY_NAME[e.class]]));

/** Whether `code` is one the node raises a class of its own for (never a name every object has, like `constructor`). */
const isNamedCode = (code: unknown): code is string => typeof code === "string" && Object.hasOwn(CLASSES, code);

/** The error for a failure: the class its `code` names, else a plain `UnbrowseError`. */
export function errorFor(message: string, status: number, code: string, body?: unknown): UnbrowseError {
  return new (isNamedCode(code) ? CLASSES[code] : UnbrowseError)(message, status, code, body);
}

/** The refusal for a request an agent client would send without its key's token. */
export function noAgentToken(): UnbrowseError {
  return errorFor("no agent token: pass { token } or set UNBROWSE_AGENT_TOKEN (Unbrowse app, Wallet, New agent key)", 401, "unauthorized");
}

/** Each status the node answers with, as its code: the first `ERRORS` names for it (422 is `unprocessable` unless the
 * body names `browser_missing`). */
const CODES: Record<number, string> = {};
for (const e of ERRORS) if (e.status > 0 && !(e.status in CODES)) CODES[e.status] = e.code;

/** An environment variable, where there is an environment (Node.js); an empty one counts as unset. */
export function env(name: string): string | undefined {
  return (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env?.[name] || undefined;
}

/** Where a client sends, and with what. */
export type Connection = {
  baseUrl: string;
  /**
   * Sent as a Bearer token. Absent: sent without one, for a proxy in front of the node that adds it. Only the owner's
   * client sends without one (a page served beside the node); an agent client refuses to, since no proxy holds an
   * agent's key.
   */
  token?: string;
  timeoutMs: number;
  fetch: typeof globalThis.fetch;
};

export function trimBase(url: string): string {
  return url.replace(/\/+$/, "");
}

/** The error for a request that got no answer: in time (`timeout`), or at all (`unreachable`). */
export function unanswered(conn: Connection, limit: number, timeout: AbortSignal | undefined, e: unknown): UnbrowseError {
  if (timeout?.aborted) return errorFor(`the node didn't answer within ${limit} ms`, 0, "timeout");
  return errorFor(`couldn't reach the node at ${conn.baseUrl || "this page's origin"}: is the Unbrowse app running? (${(e as Error).message})`, 0, "unreachable");
}

/**
 * One request to the node. Answers are JSON unless `raw`, which hands back the response itself. `timeoutMs` 0 waits
 * as long as the caller's signal lets it (a stream of events). `T` is what the caller knows the node answers (its
 * wire record, generated from agent-api.json): nothing here checks it.
 */
export async function send<T = unknown>(conn: Connection, method: "GET" | "POST", path: string, opts: { body?: unknown; signal?: AbortSignal; raw?: boolean; accept?: string; timeoutMs?: number } = {}): Promise<T> {
  const limit = opts.timeoutMs ?? conn.timeoutMs;
  const timeout = limit > 0 ? AbortSignal.timeout(limit) : undefined;
  const signals = [opts.signal, timeout].filter((s): s is AbortSignal => !!s);
  let res: Response;
  try {
    res = await conn.fetch(`${conn.baseUrl}${path}`, {
      method,
      headers: {
        ...(conn.token && { authorization: `Bearer ${conn.token}` }),
        ...(opts.body !== undefined && { "content-type": "application/json" }),
        ...(opts.accept && { accept: opts.accept }),
      },
      body: opts.body === undefined ? undefined : JSON.stringify(opts.body),
      signal: signals.length > 1 ? AbortSignal.any(signals) : signals[0],
    });
  } catch (e) {
    if (opts.signal?.aborted) throw e;
    throw unanswered(conn, limit, timeout, e);
  }
  if (res.ok && opts.raw) return res as T;
  let text: string;
  try {
    text = await res.text();
  } catch (e) {
    // The answer stopped part way: said as a request that got none is.
    if (opts.signal?.aborted) throw e;
    throw unanswered(conn, limit, timeout, e);
  }
  let parsed: { error?: unknown; code?: unknown } | undefined = undefined;
  let json = true;
  try {
    parsed = text ? JSON.parse(text) : undefined;
  } catch {
    // Not JSON: a refusal keeps it as text, below; an answer can't be read at all.
    json = false;
  }
  // The node answers JSON, or nothing. Anything else came from something else on its address (a proxy's page), and
  // reading it as nothing would fail later, as a TypeError far from here.
  if (res.ok && !json) throw errorFor(`the node at ${conn.baseUrl || "this page's origin"} answered ${path} with something that isn't JSON`, res.status, "unsupported", text);
  if (!res.ok) {
    const why = typeof parsed?.error === "string" ? parsed.error : text || res.statusText;
    // A code the node names (`browser_missing`) says more than the status; a node from before codes names none.
    const code = isNamedCode(parsed?.code) ? parsed.code : CODES[res.status] ?? `http_${res.status}`;
    throw errorFor(why, res.status, code, parsed ?? text);
  }
  return parsed as T;
}
