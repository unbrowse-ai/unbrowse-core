import { Browser, type BrowserOptions } from "./browser.js";
import { fieldsArg, inputStrings, omitEmpty, pageArg, reportTool } from "./args.js";
import { warnIgnored } from "./legacy.js";
import { toBrowseReply, toCallResult, toDoResult, toJudgeResult, toPagesResult, toReportResult, toRoute, toWhoami } from "./convert.js";
import { errorFor, noAgentToken } from "./errors.js";
import { primitiveRequest, type AgentPrimitives, type PrimitiveArgs, type PrimitiveResult } from "./generated.js";
import type * as W from "./generated.js";
import { AGENT_TOKEN_ENV, authHeader, retarget, send, tokenOf, transportFor, type Transport } from "./http.js";
import type { FoundNode, Started, StartOptions, UnbrowseNodeOptions } from "./options.js";
import type { BrowseReply, CallOptions, CallResult, Capabilities, Card, DoOptions, DoPagesOptions, DoResult, JudgeResult, Judgment, Json, PageAsk, PagesResult, Login, Report, ReportResult, Route, Whoami } from "./types.js";

/** What a method that takes nothing else takes: a signal to stop waiting. */
type Signal = { signal?: AbortSignal };

export type { UnbrowseNodeOptions } from "./options.js";

// Loaded only when a node is started: it is Node.js's alone, and a page built on this client never loads it.
const START_MODULE = "./start.js";
async function starter(): Promise<typeof import("./start.js")> {
  try {
    return await import(/* @vite-ignore */ START_MODULE);
  } catch (e) {
    // A bundle that left start.js out (a page's, or a Node app's that inlined this package) can't start a node.
    throw errorFor(`can't load ${START_MODULE} to start the node (Node.js only, beside this package): ${(e as Error).message}`, 0, "start_failed", undefined, { cause: e });
  }
}

/**
 * The Unbrowse node on this machine, as an agent sees it. Say what you want with `do`: the node calls the route that
 * does it, or learns one from the page and calls that. When the page needs hands, drive it with `browser()`; the
 * node learns from every step.
 */
export class UnbrowseNode {
  /** The browsing session this client's pages belong to (`session` in the options). */
  readonly session: string;
  private transport: Transport;
  private started: Started | null = null;
  private autoStart: StartOptions | null;
  private starting: Promise<void> | null = null;
  /** Counts `close()`s, so a start still on its way when the client is closed knows not to take over. */
  private closings = 0;
  private caps: Promise<Capabilities> | null = null;

  constructor(opts: UnbrowseNodeOptions = {}) {
    this.transport = transportFor(opts, AGENT_TOKEN_ENV);
    this.session = opts.session ?? globalThis.crypto.randomUUID();
    this.autoStart = autoStartOptions(opts);
  }

  /** The node's address: every request goes here. Setting it points the client at another node. */
  get baseUrl(): string {
    return this.transport.baseUrl;
  }
  set baseUrl(url: string) {
    this.transport = retarget(this.transport, url);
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
    this.transport = retarget(this.transport, found.baseUrl, found.token);
    this.started = found.started;
    this.caps = null;
  }

  /**
   * Stops the node this client started (`start`, `autoStart`); a node that was running already is left running. With
   * `autoStart`, the next request starts one again.
   */
  async close(): Promise<void> {
    const s = this.started;
    this.closings++;
    this.started = null;
    this.starting = null;
    this.caps = null;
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
      const closings = this.closings;
      const found = await (await starter()).findOrStartNode(opts);
      if (closings !== this.closings) {
        // Closed while it started: what it started is stopped, not taken over.
        await found.started?.stop();
        throw errorFor("this client was closed while its node started", 0, "start_failed");
      }
      this.takeOver(found);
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
    if (!tokenOf(this.transport)) throw noAgentToken();
    return send<T>(this.transport, method, path, { body, signal, timeoutMs });
  }

  /**
   * @internal One agent primitive, as its `/v1` route takes it, answering the node's wire record: the one door the
   * typed methods and the framework tools (`unbrowse/tools`) both go through. A `do` told `browser: "never"` is refused
   * here, before anything is sent, by a node from before the option, which would read past it and may open its browser.
   */
  async primitive<P extends keyof AgentPrimitives>(tool: P, args: PrimitiveArgs<P>, signal?: AbortSignal, timeoutMs?: number): Promise<PrimitiveResult<P>> {
    if (tool === "unbrowse_do" && (args as PrimitiveArgs<"unbrowse_do">).browser === "never" && !(await this.capabilitiesOnce()).takesBrowserOption) {
      throw errorFor("this node is from before do's browser option, so it can't keep a call off its browser: update the node, or leave browser unset", 0, "unsupported");
    }
    const req = primitiveRequest(tool, args);
    return this.request<PrimitiveResult<P>>(req.method, req.path, req.body, signal, timeoutMs);
  }

  /** @internal The session a page the model names belongs to: one of this client's own (`<session>:<name>`). */
  sessionFor(name?: string): string {
    return name ? `${this.session}:${name}` : this.session;
  }

  /** Which agent key this client holds, and the node it's live on. A cheap way to check the setup. */
  async whoami(opts: Signal = {}): Promise<Whoami> {
    return read(await this.primitive("unbrowse_whoami", {}, opts.signal), toWhoami);
  }

  /**
   * What the node can do now: whether it has its browser (`present`, `missing`, `installing`, or `unknown` for a node
   * from before the browser was optional), whether it fetches it itself when a goal needs it, and whether it takes
   * `do`'s `browser` option. Search and calls never need the browser; learning a page and driving one do.
   */
  async capabilities(opts: Signal = {}): Promise<Capabilities> {
    const w = await this.whoami(opts);
    const takes = w.browser !== undefined;
    return { browser: w.browser ?? "unknown", fetchesBrowser: w.fetchesBrowser === true, takesBrowserOption: takes, browserOption: takes };
  }

  /**
   * Routes this agent could verify to earn from their pools (spec §74), when the owner turned on Earn from routes I
   * use: ranked by what a UNB staked there can expect from the pool over the next window, less one check
   * (`net_per_unb`), each with the live entries to check through. The entry picked is the one the wallet answers for.
   * Answered in the node's own snake case (`wire.Candidates`), as the owner client answers the bond's other records.
   */
  verifyCandidates(opts: Signal = {}): Promise<W.Candidates> {
    return this.primitive("unbrowse_verify_candidates", {}, opts.signal);
  }

  /** @deprecated The same as `verifyCandidates`, under its earlier name (legacy.ts). */
  candidates(opts: Signal = {}): Promise<W.Candidates> {
    return this.verifyCandidates(opts);
  }

  /**
   * Stakes `amount` UNB of the owner's bond on `route` and checks it through `entry`; `amount` 0 takes it off.
   * Answered in the node's own snake case (`wire.Verified`), as `verifyCandidates` is.
   */
  verify(route: string, entry: string, amount: number, opts: Signal = {}): Promise<W.Verified> {
    return this.primitive("unbrowse_verify", { route, entry, amount }, opts.signal);
  }

  /**
   * Routes for what you want, by plain words or the site's name: this node's and other contributors' (`remote: true`,
   * with their fetch fee; `overMax` on one the owner's maximum rules out), ranked together. An empty query lists
   * every local route.
   */
  async search(query = "", opts: Signal = {}): Promise<Route[]> {
    const r = await this.primitive("unbrowse_search", { query }, opts.signal);
    return read(r, (x) => x.routes.map(toRoute));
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
    const r = await this.primitive("unbrowse_do", { goal, url: omitEmpty(opts.url), ...this.doArgs(opts) }, opts.signal);
    // One url asked is never answered as several pages.
    if (r.how === "pages") throw errorFor("the node answered several pages to one", ANSWERED, "bad_response", r);
    return read(r, (x) => toDoResult<T>(x));
  }

  /** What `do` sends beside the goal and its pages: the inputs, this client's session, and the options set. */
  private doArgs(opts: DoOptions | DoPagesOptions) {
    warnIfPaying(opts);
    return {
      inputs: inputStrings(opts.inputs ?? {}),
      session: this.session,
      browser: opts.browser === "auto" ? undefined : opts.browser,
      fields: fieldsArg(opts.fields),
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
    const r = await this.primitive("unbrowse_do", { goal, pages: pages.map(pageArg), ...this.doArgs(opts) }, opts.signal);
    // A node from before pages ran `do` for the goal and answered one: the status says it answered.
    if (r.how !== "pages") throw errorFor("this node is from before do's pages: update it, or ask for each page with do", ANSWERED, "unsupported", r);
    return read(r, (x) => toPagesResult<T>(x));
  }

  /**
   * Call a route and get the site's answer. Inputs go by the names in the route's `inputs`; values are sent as
   * strings. A call that doesn't pass resolves with `ok: false` rather than throwing: read `retry` before you run a
   * write again. Nothing waits for the owner; a network route whose fee is over the owner's per-fetch maximum is
   * refused (`payment_required`), naming both.
   */
  async call<T = Json>(routeId: string, inputs: Record<string, string | number | boolean> = {}, opts: CallOptions = {}): Promise<CallResult<T>> {
    warnIfPaying(opts);
    const args = { route_id: routeId, inputs: inputStrings(inputs), fields: fieldsArg(opts.fields) };
    const r = await this.primitive("unbrowse_call", args, opts.signal);
    return read(r, (x) => toCallResult<T>(x));
  }

  /** Logins saved on the node, as references (`vault:<site>:<account>`). Values never leave the node. */
  async logins(opts: Signal = {}): Promise<Login[]> {
    const r = await this.primitive("unbrowse_logins", {}, opts.signal);
    return r.logins;
  }

  /**
   * Payment cards saved on the node: each by its label and last four digits, with a `vault:card:<label>:<field>` reference for every field a
   * checkout asks for. Fill one into a page with the browser (`fill(target, card.number)`): the node types it, and asks the owner to approve
   * the payment first. Card numbers never leave the node.
   */
  async cards(opts: Signal = {}): Promise<Card[]> {
    const r = await this.primitive("unbrowse_logins", {}, opts.signal);
    // A node from before cards answers logins alone.
    return r.cards ?? [];
  }

  /**
   * Report a problem with Unbrowse itself, so it gets fixed: a result for another thing than asked, ok with a block page
   * or no data, a call that failed or needed a workaround, a confusing answer. Once per distinct problem, then carry
   * on. The node scrubs it (no query strings, emails, tokens or your names), adds the route's shape and your last
   * error, and sends it to be filed as a public GitHub issue on unbrowse-ai/unbrowse. Never for a site that is simply
   * down, and never with personal data. `report` in the result says whether it was sent, queued or off.
   */
  async report(r: Report, opts: Signal = {}): Promise<ReportResult> {
    // An optional field left empty isn't sent, as the node would read it as given.
    const args = {
      kind: r.kind,
      summary: r.summary,
      expected: r.expected,
      got: r.got,
      route_id: omitEmpty(r.routeId),
      goal: omitEmpty(r.goal),
      url: omitEmpty(r.url),
      // A tool name this client doesn't know goes as given, for the node to take or refuse.
      tool: reportTool(omitEmpty(r.tool)) as PrimitiveArgs<"unbrowse_report">["tool"],
      error: omitEmpty(r.error),
    };
    return read(await this.primitive("unbrowse_report", args, opts.signal), toReportResult);
  }

  /**
   * Tell the node what you saw in a route's answer, so its next answers are right: you read the answer against your
   * goal, and the node keeps what you say. `wrong` with `url` and `why`: the answer doesn't do that page (an empty
   * list, another thing, the wrong tab); `do()` for it then passes the route over and learns the page afresh, or opens
   * it for your hands. `what`: your words for what the answer really is, which the route goes by from then on.
   * `right` with `fields`: those paths are the answer, kept as the route's defaults.
   */
  async judge(j: Judgment, opts: Signal = {}): Promise<JudgeResult> {
    const args = {
      route_id: j.routeId,
      verdict: j.verdict,
      url: omitEmpty(j.url),
      why: omitEmpty(j.why),
      what: omitEmpty(j.what),
      fields: fieldsArg(j.fields),
      writes: j.writes,
    };
    return read(await this.primitive("unbrowse_judge", args, opts.signal), toJudgeResult);
  }

  /**
   * The node's browser, driven by hand, for a page that needs it (`do` says so with `how: "browse"`). Every step is recorded, and the node learns
   * routes from it as you go: each reply names them in `learned`.
   */
  browser(opts: BrowserOptions = {}): Browser {
    return new Browser(this, opts);
  }

  /**
   * One raw browse command, as `POST /v1/browse` takes it: `browse(["get", "url"])`. `browser()` gives the same with a
   * method per command; this is what it sends through.
   */
  async browse(args: string[], opts: { site?: string; goal?: string; session?: string; signal?: AbortSignal; timeoutMs?: number } = {}): Promise<BrowseReply> {
    const body = { do: args, site: omitEmpty(opts.site), goal: omitEmpty(opts.goal), session: opts.session ?? this.session };
    return read(await this.primitive("unbrowse_browse", body, opts.signal, opts.timeoutMs), toBrowseReply);
  }

  /**
   * The node as an MCP server (Streamable HTTP), for agent frameworks that take one: every agent primitive as a tool,
   * as `TOOLS` (`unbrowse/tools`) lists them. Carries the token: keep it out of logs. It needs the address and token
   * now, so it doesn't start a node (`autoStart`): make a request first, or use `Unbrowse.start()`.
   */
  mcpServer(): { type: "http"; url: string; headers: Record<string, string> } {
    const auth = authHeader(this.transport);
    if (!auth) throw noAgentToken();
    return { type: "http", url: `${this.baseUrl}/mcp`, headers: { Authorization: auth } };
  }
}

/** A spend option from before the node paid fees itself: said once, since it no longer limits anything. */
function warnIfPaying(opts: CallOptions): void {
  if (opts.paysUsd !== undefined || opts.pays !== undefined) warnIgnored("paysUsd/pays", "the node pays a route's fee up to the owner's per-fetch maximum (setMaxFetch)");
}

/** The status of an answer the client reads: the transport hands over only answers the node gave as OK. */
const ANSWERED = 200;

/** An answer read into this package's shape; one too unlike the wire's to read is `bad_response`, never a TypeError. */
function read<Wire, R>(answer: Wire, convert: (w: Wire) => R): R {
  try {
    return convert(answer);
  } catch (e) {
    if (!(e instanceof TypeError)) throw e;
    throw errorFor(`the node answered in a shape this client can't read (${e.message})`, ANSWERED, "bad_response", answer, { cause: e });
  }
}

/**
 * What `autoStart` starts with: the client's own options, then the ones it names. The address goes with them only
 * when it was named here; else the start finds it (`UNBROWSE_NODE`, else the home and port it's given).
 */
function autoStartOptions(opts: UnbrowseNodeOptions): StartOptions | null {
  const { autoStart, baseUrl, ...rest } = opts;
  if (!autoStart) return null;
  return { ...rest, ...(baseUrl && { baseUrl }), ...(typeof autoStart === "object" ? autoStart : {}) };
}
