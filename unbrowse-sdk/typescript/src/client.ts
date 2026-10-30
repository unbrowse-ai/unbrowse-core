import { Browser, type BrowserOptions } from "./browser.js";
import { DEFAULT_NODE, errorFor, env, send, trimBase, type Line } from "./http.js";
import type { BrowseReply, CallOptions, CallResult, Card, DoOptions, DoResult, Json, LearnedRoute, Login, NetworkSkipped, Report, ReportResult, Route, Whoami } from "./types.js";

/** `do` may walk a page, and a call may heal by walking it again: both can take minutes. */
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
    ...(typeof r.over_max === "string" && { overMax: r.over_max }),
  };
}

function toSkipped(s: any): NetworkSkipped | null {
  if (!s || !Array.isArray(s.entries)) return null;
  return { entries: s.entries.map((e: any) => ({ entryId: String(e.entry_id), feeUsdc: Number(e.fee_usdc) })), maxFetchUsdc: Number(s.max_fetch_usdc), why: str(s.why) ?? "" };
}

function toCall<T>(r: any): CallResult<T> {
  // A node from before the field was named for its currency sends only `paid_unb`; the amount is USDC either way.
  const paid = typeof r.paid_usdc === "number" ? r.paid_usdc : typeof r.paid_unb === "number" ? r.paid_unb : null;
  return {
    ok: r.ok === true,
    ms: r.ms ?? 0,
    data: r.data ?? null,
    error: str(r.error),
    paidUsdc: paid,
    paidUnb: paid,
    possibleCommit: r.possible_commit === true,
    retry: r.retry ?? null,
    remote: r.remote === true,
  };
}

const inputStrings = (inputs: Record<string, string | number | boolean>) => Object.fromEntries(Object.entries(inputs).map(([k, v]) => [k, String(v)]));

function toLearned(r: any): LearnedRoute {
  return { routeId: r.route_id, what: r.what ?? "", inputs: r.inputs ?? [], write: r.write === true };
}

/**
 * The Unbrowse node on this machine, as an agent sees it. Say what you want with `do`: the node calls the route that
 * does it, or learns one from the page and calls that. When the page needs hands, drive it with `browser()`; the
 * node learns from every step.
 */
export class UnbrowseNode {
  readonly baseUrl: string;
  private line: Line;

  constructor(opts: UnbrowseNodeOptions = {}) {
    this.baseUrl = trimBase(opts.baseUrl ?? env("UNBROWSE_NODE") ?? DEFAULT_NODE);
    this.line = {
      baseUrl: this.baseUrl,
      token: opts.token ?? env("UNBROWSE_AGENT_TOKEN"),
      timeoutMs: opts.timeoutMs ?? DEFAULT_TIMEOUT_MS,
      fetch: opts.fetch ?? globalThis.fetch.bind(globalThis),
    };
  }

  /** @internal */
  async request(method: "GET" | "POST", path: string, body?: unknown, signal?: AbortSignal, timeoutMs?: number): Promise<any> {
    if (!this.line.token) {
      throw errorFor(
        "no agent token: pass { token } or set UNBROWSE_AGENT_TOKEN (Unbrowse app, Wallet, New agent key)",
        401,
        "unauthorized",
      );
    }
    return send(this.line, method, path, { body, signal, timeoutMs });
  }

  /** Which agent key this client holds, and the node it's live on. A cheap way to check the setup. */
  async whoami(): Promise<Whoami> {
    return this.request("GET", "/v1/whoami");
  }

  /**
   * Routes for what you want, by plain words or the site's name: this node's and other contributors' (`remote: true`,
   * with their fetch fee; `overMax` on one the owner's maximum rules out), ranked together. An empty query lists
   * every local route.
   */
  async search(query = ""): Promise<Route[]> {
    const r = await this.request("GET", `/v1/routes?q=${encodeURIComponent(query)}`);
    return (r?.routes ?? []).map(toRoute);
  }

  /**
   * What you want, done: the route that does `goal` is called. When none does yet and you give `url` (a page that
   * does it), the node's browser walks the page once, keeps the call that answers the goal, and calls that; the
   * next `do` with the same goal skips the browser. When the page needs clicks or typing, `how` is `"browse"` and the
   * page is open in the node's browser for you to drive. Before the browser, another contributor's route for the
   * page's site may do it (`how: "network"`): the node pays its fee itself, with nothing to approve, up to the
   * owner's per-fetch maximum, and `networkSkipped` names any it passed over for costing more. A write that fails is
   * answered as it failed, never retried another way: read `result.retry`.
   */
  async do<T = Json>(goal: string, opts: DoOptions = {}): Promise<DoResult<T>> {
    const body: Record<string, unknown> = { goal, url: opts.url ?? "", inputs: inputStrings(opts.inputs ?? {}) };
    const r = await this.request("POST", "/v1/do", body, opts.signal);
    const routeFailed = r.route_failed ? { routeId: String(r.route_failed.route_id), error: str(r.route_failed.error) } : null;
    const networkSkipped = toSkipped(r.network_skipped);
    if (r.how === "browse") return { how: "browse", site: r.site ?? "", page: r.page ?? "", why: r.why ?? "", routeFailed, networkSkipped };
    if (r.how === "network") {
      const e = r.entry ?? {};
      const entry = { id: String(e.id ?? ""), contributor: e.contributor ?? "", fee: Number(e.fee ?? 0), listedAs: { site: e.listed_as?.site ?? "", what: e.listed_as?.what ?? "" } };
      return { how: "network", entry, result: toCall<T>(r.result ?? {}), routeFailed };
    }
    return { how: r.how === "learned" ? "learned" : "called", route: toRoute(r.route), result: toCall<T>(r.result ?? {}), pickedBy: str(r.picked_by), routeFailed, networkSkipped };
  }

  /**
   * Call a route and get the site's answer. Inputs go by the names in the route's `inputs`; values are sent as
   * strings. A call that doesn't pass resolves with `ok: false` rather than throwing: read `retry` before you run a
   * write again. Nothing waits for the owner; a network route whose fee is over the owner's per-fetch maximum is
   * refused (`payment_required`), naming both.
   */
  async call<T = Json>(routeId: string, inputs: Record<string, string | number | boolean> = {}, opts: CallOptions = {}): Promise<CallResult<T>> {
    const body: Record<string, unknown> = { inputs: inputStrings(inputs) };
    return toCall<T>(await this.request("POST", `/v1/routes/${encodeURIComponent(routeId)}/call`, body, opts.signal));
  }

  /** Logins saved on the node, as references (`vault:<site>:<account>`). Values never leave the node. */
  async logins(): Promise<Login[]> {
    const r = await this.request("GET", "/v1/logins");
    return r?.logins ?? [];
  }

  /**
   * Payment cards saved on the node: each by its label and last four digits, with a `vault:card:<label>:<field>` reference for every field a
   * checkout asks for. Fill one into a page with the browser (`fill(target, card.number)`): the node types it, and asks the owner to approve
   * the payment first. Card numbers never leave the node.
   */
  async cards(): Promise<Card[]> {
    const r = await this.request("GET", "/v1/logins");
    return r?.cards ?? [];
  }

  /**
   * Report a problem with Unbrowse itself, so it gets fixed: a result for another thing than asked, ok with a block page
   * or no data, a call that failed or needed a workaround, a confusing answer. Once per distinct problem, then carry
   * on. The node scrubs it (no query strings, emails, tokens or your names), adds the route's shape and your last
   * error, and sends it to be filed as a public GitHub issue on unbrowse-ai/unbrowse. Never for a site that is simply
   * down, and never with personal data. `report` in the result says whether it was sent, queued or off.
   */
  async report(r: Report, opts: { signal?: AbortSignal } = {}): Promise<ReportResult> {
    const body: Record<string, unknown> = { kind: r.kind, summary: r.summary, expected: r.expected, got: r.got };
    for (const [k, v] of [["route_id", r.routeId], ["goal", r.goal], ["url", r.url], ["tool", r.tool], ["error", r.error]] as const) {
      if (v) body[k] = v;
    }
    const x = await this.request("POST", "/v1/report", body, opts.signal);
    return {
      report: x.report,
      issue: str(x.issue),
      newIssue: x.new_issue === true,
      why: str(x.why),
      fingerprint: x.fingerprint ?? "",
      scrubbed: x.scrubbed ?? {},
      contents: x.contents ?? null,
    };
  }

  /**
   * The node's browser, driven by hand, for a page that needs it (`do` says so with `how: "browse"`). Every step is recorded, and the node learns
   * routes from it as you go: each reply names them in `learned`.
   */
  browser(opts: BrowserOptions = {}): Browser {
    return new Browser(this, opts);
  }

  /** @internal One raw browse command, as `POST /v1/browse` takes it. */
  async browse(args: string[], opts: { site?: string; goal?: string; signal?: AbortSignal; timeoutMs?: number } = {}): Promise<BrowseReply> {
    const r = await this.request("POST", "/v1/browse", { do: args, site: opts.site ?? "", goal: opts.goal ?? "" }, opts.signal, opts.timeoutMs);
    return {
      site: r.site ?? "",
      output: r.output ?? "",
      learned: (r.learned ?? []).map(toLearned),
      routeForGoal: r.route_for_goal ? toLearned(r.route_for_goal) : null,
      note: str(r.note),
      owner: r.owner === "done" || r.owner === "declined" || r.owner === "no_answer" ? r.owner : null,
      url: str(r.url),
    };
  }

  /**
   * The node as an MCP server (Streamable HTTP), for agent frameworks that take one: tools `unbrowse_do`,
   * `unbrowse_browse`, `unbrowse_search` and `unbrowse_call`. Carries the token: keep it out of logs.
   */
  mcpServer(): { type: "http"; url: string; headers: Record<string, string> } {
    if (!this.line.token) throw errorFor("no agent token: pass { token } or set UNBROWSE_AGENT_TOKEN", 401, "unauthorized");
    return { type: "http", url: `${this.baseUrl}/mcp`, headers: { Authorization: `Bearer ${this.line.token}` } };
  }
}
