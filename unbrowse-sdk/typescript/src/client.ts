import { Browser, type BrowserOptions } from "./browser.js";
import type { BrowseReply, CallOptions, CallResult, Json, LearnRequest, LearnResult, LearnedRoute, Login, Route, Whoami } from "./types.js";

export const DEFAULT_NODE = "http://127.0.0.1:7788";

/** Learning walks a page and a call may heal by walking it again: both can take minutes. */
const DEFAULT_TIMEOUT_MS = 330_000;

export type UnbrowseNodeOptions = {
  /** The agent token from the setup the Unbrowse app shows when it makes the key. Defaults to `UNBROWSE_AGENT_TOKEN`. */
  token?: string;
  /** The node's address. Defaults to `UNBROWSE_NODE`, then http://127.0.0.1:7788. */
  baseUrl?: string;
  /** Per-request timeout. Defaults to 330 s. */
  timeoutMs?: number;
  fetch?: typeof globalThis.fetch;
};

/**
 * Why a request failed. `code` is read from the HTTP status, since the node answers `{ "error": "<why>" }`:
 *
 * - `bad_request` (400): a call the node couldn't run with these inputs
 * - `unauthorized` (401): no token, or a key that is unknown, revoked or expired
 * - `payment_required` (402): a paid route this key isn't authorised for, or past its cap
 * - `forbidden` (403): the owner declined (or didn't answer in five minutes), or turned learning off
 * - `not_found` (404): no such route
 * - `unprocessable` (422): the browser or the learner couldn't do it; `message` says why
 * - `unavailable` (503): the node is paused by its owner, or waiting for Keychain access
 * - `unreachable` / `timeout` (status 0): the node isn't running, or didn't answer in time
 */
export class UnbrowseError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly code: string,
    readonly body?: unknown,
  ) {
    super(message);
    this.name = "UnbrowseError";
  }
}

const CODES: Record<number, string> = {
  400: "bad_request",
  401: "unauthorized",
  402: "payment_required",
  403: "forbidden",
  404: "not_found",
  422: "unprocessable",
  502: "bad_gateway",
  503: "unavailable",
};

function env(name: string): string | undefined {
  return (globalThis as { process?: { env?: Record<string, string | undefined> } }).process?.env?.[name];
}

const str = (v: unknown): string | null => (typeof v === "string" ? v : null);

function toRoute(r: any): Route {
  return {
    id: String(r.id),
    site: r.site ?? "",
    what: r.what ?? "",
    remote: r.remote === true,
    ...(r.method !== undefined && { method: r.method }),
    ...(r.path !== undefined && { path: r.path }),
    ...(r.write !== undefined && { write: r.write }),
    ...(r.listed !== undefined && { listed: r.listed }),
    ...(r.yours !== undefined && { yours: r.yours }),
    ...(Array.isArray(r.inputs) && { inputs: r.inputs }),
    ...(r.contributor !== undefined && { contributor: r.contributor }),
    ...(r.fee !== undefined && { fee: r.fee }),
  };
}

function toLearned(r: any): LearnedRoute {
  return { routeId: r.route_id, what: r.what ?? "", inputs: r.inputs ?? [], write: r.write === true };
}

/**
 * The Unbrowse node on this machine, as an agent sees it: find a route, learn one when none fits, call it.
 * Drive a page by hand with `browser()` when no route does the job yet; the node learns routes from that too.
 */
export class UnbrowseNode {
  readonly baseUrl: string;
  private token?: string;
  private timeoutMs: number;
  private fetchImpl: typeof globalThis.fetch;

  constructor(opts: UnbrowseNodeOptions = {}) {
    this.baseUrl = (opts.baseUrl ?? env("UNBROWSE_NODE") ?? DEFAULT_NODE).replace(/\/+$/, "");
    this.token = opts.token ?? env("UNBROWSE_AGENT_TOKEN");
    this.timeoutMs = opts.timeoutMs ?? DEFAULT_TIMEOUT_MS;
    this.fetchImpl = opts.fetch ?? globalThis.fetch.bind(globalThis);
  }

  /** @internal */
  async request(method: "GET" | "POST", path: string, body?: unknown, signal?: AbortSignal): Promise<any> {
    if (!this.token) {
      throw new UnbrowseError(
        "no agent token: pass { token } or set UNBROWSE_AGENT_TOKEN (Unbrowse app, Wallet, New agent key)",
        401,
        "unauthorized",
      );
    }
    const timeout = AbortSignal.timeout(this.timeoutMs);
    let res: Response;
    try {
      res = await this.fetchImpl(`${this.baseUrl}${path}`, {
        method,
        headers: {
          authorization: `Bearer ${this.token}`,
          ...(body !== undefined && { "content-type": "application/json" }),
        },
        body: body === undefined ? undefined : JSON.stringify(body),
        signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
      });
    } catch (e) {
      if (signal?.aborted) throw e;
      if (timeout.aborted) {
        throw new UnbrowseError(`the node didn't answer within ${this.timeoutMs} ms`, 0, "timeout");
      }
      throw new UnbrowseError(`couldn't reach the node at ${this.baseUrl}: is the Unbrowse app running? (${(e as Error).message})`, 0, "unreachable");
    }
    const text = await res.text();
    let parsed: any = undefined;
    try {
      parsed = text ? JSON.parse(text) : undefined;
    } catch {
      // Not JSON: kept as text in the error below.
    }
    if (!res.ok) {
      const why = str(parsed?.error) ?? (text || res.statusText);
      throw new UnbrowseError(why, res.status, CODES[res.status] ?? `http_${res.status}`, parsed ?? text);
    }
    return parsed;
  }

  /** Which agent key this client holds, and the node it's live on. A cheap way to check the setup. */
  async whoami(): Promise<Whoami> {
    return this.request("GET", "/v1/whoami");
  }

  /**
   * Routes for what you want, by plain words or the site's name. This node's routes first; when it has none, routes
   * other nodes serve (`remote: true`, cost UNB). An empty query lists every local route.
   */
  async search(query = ""): Promise<Route[]> {
    const r = await this.request("GET", `/v1/routes?q=${encodeURIComponent(query)}`);
    return (r?.routes ?? []).map(toRoute);
  }

  /**
   * Have the node learn a route. Given a `url`, its browser walks the page once and keeps the request that answers
   * `goal`. With `browsed: true`, it learns from what you did in `browser()` instead: what you typed becomes the
   * route's inputs. Takes seconds to a minute.
   */
  async learn(request: LearnRequest, opts: { signal?: AbortSignal } = {}): Promise<LearnResult> {
    const r = await this.request("POST", "/v1/learn", { url: request.url ?? "", goal: request.goal, browsed: request.browsed === true }, opts.signal);
    return { route: toRoute(r.route), pickedBy: r.picked_by ?? "", notes: r.notes ?? [] };
  }

  /**
   * Call a route and get the site's answer. Inputs go by the names in the route's `inputs`; values are sent as
   * strings. A call that doesn't pass resolves with `ok: false` rather than throwing: read `retry` before you run a
   * write again.
   */
  async call<T = Json>(routeId: string, inputs: Record<string, string | number | boolean> = {}, opts: CallOptions = {}): Promise<CallResult<T>> {
    const body: Record<string, unknown> = { inputs: Object.fromEntries(Object.entries(inputs).map(([k, v]) => [k, String(v)])) };
    if (opts.paysUsd !== undefined) body.pays_usd = opts.paysUsd;
    if (opts.pays) body.pays = true;
    const r = await this.request("POST", `/v1/routes/${encodeURIComponent(routeId)}/call`, body, opts.signal);
    return {
      ok: r.ok === true,
      ms: r.ms ?? 0,
      data: r.data ?? null,
      error: str(r.error),
      paidUnb: typeof r.paid_unb === "number" ? r.paid_unb : null,
      possibleCommit: r.possible_commit === true,
      retry: r.retry ?? null,
      remote: r.remote === true,
    };
  }

  /** Logins saved on the node, as references (`vault:<site>:<account>`). Values never leave the node. */
  async logins(): Promise<Login[]> {
    const r = await this.request("GET", "/v1/logins");
    return r?.logins ?? [];
  }

  /**
   * The node's browser, driven by hand, for what no route does yet. Every step is recorded, and the node learns
   * routes from it as you go: each reply names them in `learned`.
   */
  browser(opts: BrowserOptions = {}): Browser {
    return new Browser(this, opts);
  }

  /** @internal One raw browse command, as `POST /v1/browse` takes it. */
  async browse(args: string[], opts: { site?: string; goal?: string; signal?: AbortSignal } = {}): Promise<BrowseReply> {
    const r = await this.request("POST", "/v1/browse", { do: args, site: opts.site ?? "", goal: opts.goal ?? "" }, opts.signal);
    return {
      site: r.site ?? "",
      output: r.output ?? "",
      learned: (r.learned ?? []).map(toLearned),
      routeForGoal: r.route_for_goal ? toLearned(r.route_for_goal) : null,
      note: str(r.note),
    };
  }

  /**
   * The node as an MCP server (Streamable HTTP), for agent frameworks that take one: tools `unbrowse_search`,
   * `unbrowse_learn`, `unbrowse_call` and `unbrowse_browse`. Carries the token: keep it out of logs.
   */
  mcpServer(): { type: "http"; url: string; headers: Record<string, string> } {
    if (!this.token) throw new UnbrowseError("no agent token: pass { token } or set UNBROWSE_AGENT_TOKEN", 401, "unauthorized");
    return { type: "http", url: `${this.baseUrl}/mcp`, headers: { Authorization: `Bearer ${this.token}` } };
  }
}
