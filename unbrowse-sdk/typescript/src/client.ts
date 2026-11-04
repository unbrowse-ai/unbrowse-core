import { Browser, type BrowserOptions } from "./browser.js";
import { given, inputStrings, toBrowseReply, toCall, toDoResult, toJudgeResult, toPagesResult, toReportResult, toRoute, toWhoami } from "./convert.js";
import { errorFor, noAgentToken } from "./errors.js";
import { primitiveRequest, type AgentPrimitives, type PrimitiveArgs, type PrimitiveResult } from "./generated.js";
import { env, send, transportFor, type Transport } from "./http.js";
import type { FoundNode, Started, StartOptions, UnbrowseNodeOptions } from "./options.js";
import type { BrowseReply, CallOptions, CallResult, Capabilities, Card, DoOptions, DoPagesOptions, DoResult, JudgeResult, Judgment, Json, PageAsk, PagesResult, Login, Report, ReportResult, Route, Whoami } from "./types.js";

export type { UnbrowseNodeOptions } from "./options.js";

// Loaded only when a node is started: it is Node.js's alone, and a page built on this client never loads it.
const START = "./start.js";
async function starter(): Promise<typeof import("./start.js")> {
  return import(/* @vite-ignore */ START);
}

/**
 * The Unbrowse node on this machine, as an agent sees it. Say what you want with `do`: the node calls the route that
 * does it, or learns one from the page and calls that. When the page needs hands, drive it with `browser()`; the
 * node learns from every step.
 */
export class UnbrowseNode {
  baseUrl: string;
  /** The browsing session this client's pages belong to (`session` in the options). */
  readonly session: string;
  private transport: Transport;
  private started: Started | null = null;
  private autoStart: StartOptions | null;
  private starting: Promise<void> | null = null;
  private caps: Promise<Capabilities> | null = null;

  constructor(opts: UnbrowseNodeOptions = {}) {
    this.transport = transportFor(opts, "UNBROWSE_AGENT_TOKEN");
    this.baseUrl = this.transport.baseUrl;
    this.session = opts.session ?? globalThis.crypto.randomUUID();
    // The address goes to the start only when it was named: else the start finds it from the home and port it's given.
    const { autoStart, baseUrl, ...rest } = opts;
    const named = baseUrl ?? env("UNBROWSE_NODE");
    this.autoStart = autoStart ? { ...rest, ...(named && { baseUrl: named }), ...(typeof autoStart === "object" ? autoStart : {}) } : null;
  }

  /**
   * Node.js only. The node on this machine, started when none is running: the `unbrowse-node` program the package
   * brought (or `UNBROWSE_BIN`'s, or `program`), with no window, waited for until it answers, and an agent token read
   * from it when none is given. No browser is needed: the node serves search, calls and whoami without one. `close()`
   * stops a node this started and leaves one that was running already. Without a node program, it says how to get one.
   */
  static async start(opts: StartOptions = {}): Promise<UnbrowseNode> {
    const found = await (await starter()).findOrStartNode(opts);
    const node = new UnbrowseNode({ ...opts, baseUrl: found.baseUrl, token: found.token });
    node.started = found.started;
    return node;
  }

  /** Takes over the node `autoStart` found or started, the first time a request needs it. */
  private takeOver(found: FoundNode) {
    this.baseUrl = found.baseUrl;
    this.transport = { ...this.transport, baseUrl: found.baseUrl, token: found.token ?? this.transport.token };
    this.started = found.started;
    this.caps = null;
  }

  /** Stops the node this client started (`start`, `autoStart`); a node that was running already is left running. */
  async close(): Promise<void> {
    const s = this.started;
    this.started = null;
    if (s) await s.stop();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }

  /** Starts the node once, the first time a request needs it, when `autoStart` says to. */
  private async ensureStarted(): Promise<void> {
    if (!this.autoStart || this.started) return;
    this.starting ??= (async () => {
      // A token given in the options goes with it; one in the environment is for the start to weigh (it may be another
      // node's).
      const opts: StartOptions = { ...this.autoStart, fetch: this.transport.fetch };
      this.takeOver(await (await starter()).findOrStartNode(opts));
    })();
    try {
      await this.starting;
    } catch (e) {
      this.starting = null;
      throw e;
    }
  }

  /** @internal One request to the node's agent API, with this client's token, answering the node's JSON. */
  async request<T = unknown>(method: "GET" | "POST", path: string, body?: unknown, signal?: AbortSignal, timeoutMs?: number): Promise<T> {
    await this.ensureStarted();
    if (!this.transport.token) throw noAgentToken();
    return send<T>(this.transport, method, path, { body, signal, timeoutMs });
  }

  /** One agent primitive, as its `/v1` route takes it, answering the node's wire record. */
  private primitive<P extends keyof AgentPrimitives>(tool: P, args: PrimitiveArgs<P>, signal?: AbortSignal, timeoutMs?: number): Promise<PrimitiveResult<P>> {
    const req = primitiveRequest(tool, args);
    return this.request<PrimitiveResult<P>>(req.method, req.path, req.body, signal, timeoutMs);
  }

  /** Which agent key this client holds, and the node it's live on. A cheap way to check the setup. */
  async whoami(): Promise<Whoami> {
    return toWhoami(await this.primitive("unbrowse_whoami", {}));
  }

  /**
   * What the node can do now: whether it has its browser (`present`, `missing`, `installing`, or `unknown` for a node
   * from before the browser was optional), whether it fetches it itself when a goal needs it, and whether it takes
   * `do`'s `browser` option. Search and calls never need the browser; learning a page and driving one do.
   */
  async capabilities(): Promise<Capabilities> {
    const w = await this.whoami();
    return { browser: w.browser ?? "unknown", fetchesBrowser: w.browserFetch === true, browserOption: w.browser !== undefined };
  }

  /**
   * Routes this agent could verify to earn from their pools (spec §74), when the owner turned on Earn from routes I
   * use: ranked by what a UNB staked there can expect from the pool over the next window, less one check
   * (`net_per_unb`), each with the live entries to check through. The entry picked is the one the wallet answers for.
   */
  candidates(): Promise<PrimitiveResult<"unbrowse_verify_candidates">> {
    return this.primitive("unbrowse_verify_candidates", {});
  }

  /** Stakes `amount` UNB of the owner's bond on `route` and checks it through `entry`; `amount` 0 takes it off. */
  verify(route: string, entry: string, amount: number): Promise<PrimitiveResult<"unbrowse_verify">> {
    return this.primitive("unbrowse_verify", { route, entry, amount });
  }

  /**
   * Routes for what you want, by plain words or the site's name: this node's and other contributors' (`remote: true`,
   * with their fetch fee; `overMax` on one the owner's maximum rules out), ranked together. An empty query lists
   * every local route.
   */
  async search(query = ""): Promise<Route[]> {
    const r = await this.primitive("unbrowse_search", { query });
    return (r?.routes ?? []).map(toRoute);
  }

  /**
   * What you want, done: the route that does `goal` is called. When none does yet and you give `url` (a page that
   * does it), the node's browser walks the page once, keeps the call that answers the goal, and calls that; the
   * next `do` with the same goal skips the browser. When the page needs clicks or typing, `how` is `"browse"` and the
   * page is open in the node's browser for you to drive. Before the browser, another contributor's route for the
   * page's site may do it (`how: "network"`): the node pays its fee itself, with nothing to approve, up to the
   * owner's per-fetch maximum, `networkSkipped` names any it passed over for costing more, and `paymentRefused` one whose
   * fee this agent's daily limit or balance couldn't cover. A write that fails is
   * answered as it failed, never retried another way: read `result.retry`.
   */
  async do<T = Json>(goal: string, opts: DoOptions = {}): Promise<DoResult<T>> {
    if (opts.browser === "never" && !(await this.capabilitiesOnce()).browserOption) {
      // A node from before the option reads past it and may open its browser: "never" isn't sent where it can't hold.
      throw errorFor("this node is from before do's browser option, so it can't keep a call off its browser: update the node, or leave browser unset", 0, "unsupported");
    }
    const r = await this.primitive("unbrowse_do", { goal, url: opts.url ?? "", ...this.doArgs(opts) }, opts.signal);
    return toDoResult<T>(r);
  }

  /** What `do` sends beside the goal and its pages: the inputs, this client's session, and the options set. */
  private doArgs(opts: DoOptions | DoPagesOptions) {
    return {
      inputs: inputStrings(opts.inputs ?? {}),
      session: this.session,
      ...(opts.browser && opts.browser !== "auto" && { browser: opts.browser }),
      ...(opts.fields?.length && { fields: opts.fields }),
    };
  }

  /** The node's capabilities, asked once per client (and again after a failed ask, or a node taken over). */
  private capabilitiesOnce(): Promise<Capabilities> {
    this.caps ??= this.capabilities().catch((e) => {
      this.caps = null;
      throw e;
    });
    return this.caps;
  }

  /**
   * Several pages at once, each done as `do` does one url, side by side on the node. Within a site its first page goes
   * first, so a route learned there answers the site's other pages (another coin's, item's or user's) in one call
   * each. Each answer is cut to how it went, its time and its data; a page that needs clicks or typing says so
   * (`how: "browse"`) and isn't opened: ask `do` for it alone. At most 100 pages.
   */
  async doPages<T = Json>(goal: string, pages: PageAsk[], opts: DoPagesOptions = {}): Promise<PagesResult<T>> {
    const asked = pages.map((p) => (typeof p === "string" ? { url: p } : { url: p.url, ...(p.goal && { goal: p.goal }), ...(p.inputs && { inputs: inputStrings(p.inputs) }) }));
    const r = await this.primitive("unbrowse_do", { goal, pages: asked, ...this.doArgs(opts) }, opts.signal);
    return toPagesResult<T>(r);
  }

  /**
   * Call a route and get the site's answer. Inputs go by the names in the route's `inputs`; values are sent as
   * strings. A call that doesn't pass resolves with `ok: false` rather than throwing: read `retry` before you run a
   * write again. Nothing waits for the owner; a network route whose fee is over the owner's per-fetch maximum is
   * refused (`payment_required`), naming both.
   */
  async call<T = Json>(routeId: string, inputs: Record<string, string | number | boolean> = {}, opts: CallOptions = {}): Promise<CallResult<T>> {
    return toCall<T>(await this.primitive("unbrowse_call", { route_id: routeId, inputs: inputStrings(inputs), ...(opts.fields?.length && { fields: opts.fields }) }, opts.signal));
  }

  /** Logins saved on the node, as references (`vault:<site>:<account>`). Values never leave the node. */
  async logins(): Promise<Login[]> {
    const r = await this.primitive("unbrowse_logins", {});
    return r?.logins ?? [];
  }

  /**
   * Payment cards saved on the node: each by its label and last four digits, with a `vault:card:<label>:<field>` reference for every field a
   * checkout asks for. Fill one into a page with the browser (`fill(target, card.number)`): the node types it, and asks the owner to approve
   * the payment first. Card numbers never leave the node.
   */
  async cards(): Promise<Card[]> {
    const r = await this.primitive("unbrowse_logins", {});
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
    // An optional field left empty isn't sent, as the node would read it as given.
    const x = await this.primitive(
      "unbrowse_report",
      {
        kind: r.kind,
        summary: r.summary,
        expected: r.expected,
        got: r.got,
        route_id: given(r.routeId),
        goal: given(r.goal),
        url: given(r.url),
        // The node takes a tool with or without its `unbrowse_`.
        tool: given(r.tool) as PrimitiveArgs<"unbrowse_report">["tool"],
        error: given(r.error),
      },
      opts.signal,
    );
    return toReportResult(x);
  }

  /**
   * Tell the node what you saw in a route's answer, so its next answers are right: you read the answer against your
   * goal, and the node keeps what you say. `wrong` with `url` and `why`: the answer doesn't do that page (an empty
   * list, another thing, the wrong tab); `do()` for it then passes the route over and learns the page afresh, or opens
   * it for your hands. `what`: your words for what the answer really is, which the route goes by from then on.
   * `right` with `fields`: those paths are the answer, kept as the route's defaults.
   */
  async judge(j: Judgment, opts: { signal?: AbortSignal } = {}): Promise<JudgeResult> {
    const x = await this.primitive(
      "unbrowse_judge",
      { route_id: j.routeId, verdict: j.verdict, url: given(j.url), why: given(j.why), what: given(j.what), fields: j.fields?.length ? j.fields : undefined, writes: j.writes },
      opts.signal,
    );
    return toJudgeResult(x);
  }

  /**
   * The node's browser, driven by hand, for a page that needs it (`do` says so with `how: "browse"`). Every step is recorded, and the node learns
   * routes from it as you go: each reply names them in `learned`.
   */
  browser(opts: BrowserOptions = {}): Browser {
    return new Browser(this, opts);
  }

  /** @internal One raw browse command, as `POST /v1/browse` takes it. */
  async browse(args: string[], opts: { site?: string; goal?: string; session?: string; signal?: AbortSignal; timeoutMs?: number } = {}): Promise<BrowseReply> {
    const r = await this.primitive("unbrowse_browse", { do: args, site: opts.site ?? "", goal: opts.goal ?? "", session: opts.session ?? this.session }, opts.signal, opts.timeoutMs);
    return toBrowseReply(r);
  }

  /**
   * The node as an MCP server (Streamable HTTP), for agent frameworks that take one: tools `unbrowse_do`,
   * `unbrowse_browse`, `unbrowse_search`, `unbrowse_call` and `unbrowse_report`. Carries the token: keep it out of logs.
   */
  mcpServer(): { type: "http"; url: string; headers: Record<string, string> } {
    if (!this.transport.token) throw noAgentToken();
    return { type: "http", url: `${this.baseUrl}/mcp`, headers: { Authorization: `Bearer ${this.transport.token}` } };
  }
}
