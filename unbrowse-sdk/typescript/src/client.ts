import { Browser, type BrowserOptions } from "./browser.js";
import { CALL_WAIT_MS, primitiveRequest, type AgentPrimitives, type PrimitiveArgs, type PrimitiveResult } from "./generated.js";
import type * as W from "./generated.js";
import { DEFAULT_NODE, errorFor, env, noAgentToken, send, trimBase, type Connection } from "./http.js";
import type { Found, StartOptions, Started } from "./start.js";
import type { AnswerField, AnswerFields, LinkPreview, BrowseReply, CallOptions, CallResult, Capabilities, Card, Cut, DoOptions, DoPagesOptions, DoResult, JudgeResult, Judgment, Json, PageAsk, PagesResult, LearnedRoute, Login, NetworkOffers, NetworkSkipped, PaymentRefused, Report, ReportResult, Reputation, Route, RouteFailure, Truncated, Whoami } from "./types.js";

export type UnbrowseNodeOptions = {
  /** The agent token from the setup the Unbrowse app shows when it makes the key. Defaults to `UNBROWSE_AGENT_TOKEN`. */
  token?: string;
  /** The node's address. Defaults to `UNBROWSE_NODE`, then http://127.0.0.1:7788. */
  baseUrl?: string;
  /** Per-request timeout. Defaults to 330 s. */
  timeoutMs?: number;
  fetch?: typeof globalThis.fetch;
  /**
   * The browsing session this client's pages belong to: each session has its own tab in a site's browser on the node,
   * so agents browsing the same site at once each read and drive their own page, even on one key. Defaults to one
   * drawn fresh for this client; pass the same name to pick up a page another client of yours opened.
   */
  session?: string;
  /**
   * Node.js only: start the node on this machine on the first request, when none answers (or no token is given), as
   * `Unbrowse.start()` does with these options; `close()` stops it again, and the next request starts it again. Off
   * by default.
   */
  autoStart?: boolean | StartOptions;
};

// Loaded only when a node is started: it is Node.js's alone, and a page built on this client never loads it.
const START = "./start.js";
function starter(): Promise<typeof import("./start.js")> {
  return import(/* @vite-ignore */ START);
}

// The converters below read the node's wire records (generated.ts, from agent-api.json) into this package's camel
// case. They take the wire types, so a field the node renames or drops fails to compile here rather than reading as
// undefined; the fallbacks are for a node older than the manifest.

const str = (v: unknown): string | null => (typeof v === "string" ? v : null);

/** An optional field left empty isn't sent: the node would read it as given. */
const given = (v: string | undefined) => (v ? v : undefined);

/** A field of the answer `data` leaves out, by its path, as `fields.more` lists it. */
const toField = (f: W.AnswerField): AnswerField => ({ path: f.path, kind: f.kind, ...(f.example !== undefined && { example: f.example }) });

function toReputation(r: W.Reputation | undefined): Reputation | undefined {
  if (!r) return undefined;
  return {
    default: r.default === true,
    unverified: r.unverified !== false,
    countedUses: Number(r.counted_uses ?? 0),
    passRate: Number(r.pass_rate ?? 0),
    unavailable: r.unavailable === true,
    version: Number(r.version ?? 0),
  };
}

function toRoute(r: W.Route): Route {
  if ("remote" in r) {
    // Another node's site and goal are its lister's words, unchecked: the node keeps them under `listed_as`, never
    // under the keys its own routes are described by, and so does this.
    return {
      id: String(r.id),
      site: "",
      what: "",
      remote: true,
      ...(r.listed_as && { listedAs: { site: r.listed_as.site ?? "", what: r.listed_as.what ?? "" } }),
      contributor: r.contributor,
      fee: r.fee,
      ...(typeof r.over_max === "string" && { overMax: r.over_max }),
      ...(r.link && { link: r.link }),
      ...(r.reputation && { reputation: toReputation(r.reputation) }),
    };
  }
  return {
    id: String(r.id),
    site: r.site ?? "",
    what: r.what ?? "",
    remote: false,
    ...(r.method !== undefined && { method: r.method }),
    ...(r.path !== undefined && { path: r.path }),
    ...(r.write !== undefined && { write: r.write }),
    ...(r.listed !== undefined && { listed: r.listed }),
    ...(r.yours !== undefined && { yours: r.yours }),
    ...(Array.isArray(r.inputs) && { inputs: r.inputs }),
  };
}

function toSkipped(s: W.NetworkSkipped | undefined): NetworkSkipped | null {
  if (!s || !Array.isArray(s.entries)) return null;
  return { entries: s.entries.map((e) => ({ entryId: String(e.entry_id), feeUsdc: Number(e.fee_usdc) })), maxFetchUsdc: Number(s.max_fetch_usdc), why: str(s.why) ?? "" };
}

function toOffers(o: W.NetworkOffers | undefined): NetworkOffers | null {
  if (!o || !Array.isArray(o.entries)) return null;
  return { entries: o.entries.map((e) => ({ entryId: String(e.entry_id), what: str(e.what) ?? "", feeUsdc: Number(e.fee_usdc) })), next: str(o.next) ?? "" };
}

function toRefused(p: W.PaymentRefused | undefined): PaymentRefused | null {
  if (!p || typeof p !== "object") return null;
  return { entryId: String(p.entry_id ?? ""), error: str(p.error) ?? "", why: str(p.why) ?? "" };
}

function toTruncated(t: W.Truncated | null | undefined): Truncated | null {
  if (!t || typeof t !== "object") return null;
  const cuts: Cut[] = Array.isArray(t.cuts)
    ? t.cuts.map((c: W.Cut) => ({ at: String(c.at ?? ""), kept: Number(c.kept ?? 0), total: Number(c.total ?? 0), unit: c.unit === "chars" ? "chars" : "items" }))
    : [];
  return { keptBytes: Number(t.kept_bytes ?? 0), totalBytes: Number(t.total_bytes ?? 0), cuts, whole: str(t.whole), note: str(t.note) ?? "" };
}

function toFailure(f: W.RouteFailure | undefined): RouteFailure | null {
  if (!f) return null;
  // A network entry that failed is named by its entry; the public shape has one id for either.
  return { routeId: String("route_id" in f ? f.route_id : f.entry_id), error: str(f.error) };
}

/** What a `do` that didn't go through the network says about it: routes it passed over, offered, or couldn't pay for. */
function toNetworkNotes(r: { network_skipped?: W.NetworkSkipped; network_offers?: W.NetworkOffers; payment_refused?: W.PaymentRefused }) {
  return { networkSkipped: toSkipped(r.network_skipped), networkOffers: toOffers(r.network_offers), paymentRefused: toRefused(r.payment_refused) };
}

function toFields(f: W.Fields): AnswerFields {
  return { returned: f.returned ?? [], more: (f.more ?? []).map(toField), moreTotal: f.more_total ?? 0, whole: f.whole === true };
}

function toCall<T>(r: W.CallResult): CallResult<T> {
  // A node from before the field was named for its currency sends only `paid_unb`; the amount is USDC either way.
  const paid = typeof r.paid_usdc === "number" ? r.paid_usdc : typeof r.paid_unb === "number" ? r.paid_unb : null;
  return {
    ok: r.ok === true,
    ms: r.ms ?? 0,
    data: (r.data ?? null) as T | null,
    truncated: toTruncated(r.truncated),
    error: str(r.error),
    paidUsdc: paid,
    paidUnb: paid,
    possibleCommit: r.possible_commit === true,
    retry: r.retry ?? null,
    // Every call runs on this node: a network route's body is fetched and run here (`network.ran_on` says so), so
    // the node sends no `remote` on a call.
    remote: false,
    fields: r.fields ? toFields(r.fields) : null,
    ...(r.bounties && { bounties: r.bounties }),
  };
}

const inputStrings = (inputs: Record<string, string | number | boolean>) => Object.fromEntries(Object.entries(inputs).map(([k, v]) => [k, String(v)]));

/** What `do` sends beside its goal and pages, from its options: the inputs, the session, and what's asked of the browser and the answer. */
function doArgs(opts: DoPagesOptions, session: string) {
  return {
    inputs: inputStrings(opts.inputs ?? {}),
    session,
    ...(opts.browser && opts.browser !== "auto" && { browser: opts.browser }),
    ...(opts.fields?.length && { fields: opts.fields }),
  };
}

function toLearned(r: W.LearnedRoute): LearnedRoute {
  return { routeId: r.route_id, what: r.what ?? "", inputs: r.inputs ?? [], write: r.write === true };
}

/**
 * The Unbrowse node on this machine, as an agent sees it. Say what you want with `do`: the node calls the route that
 * does it, or learns one from the page and calls that. When the page needs hands, drive it with `browser()`; the
 * node learns from every step.
 */
export class UnbrowseNode {
  /** The browsing session this client's pages belong to (`session` in the options). */
  readonly session: string;
  private conn: Connection;
  /** The node process this client started, which `close()` stops. */
  private started: Started | null = null;
  /** How to find or start the node when it's gone (`autoStart`, or `start`'s options); null when this never starts one. */
  private autoStart: StartOptions | null;
  private starting: Promise<void> | null = null;
  /** The node `autoStart` found or started, as far as this client has seen, is still there. */
  private found = false;
  private caps: Promise<Capabilities> | null = null;

  constructor(opts: UnbrowseNodeOptions = {}) {
    this.session = opts.session ?? globalThis.crypto.randomUUID();
    this.conn = {
      baseUrl: trimBase(opts.baseUrl ?? env("UNBROWSE_NODE") ?? DEFAULT_NODE),
      token: opts.token ?? env("UNBROWSE_AGENT_TOKEN"),
      timeoutMs: opts.timeoutMs ?? CALL_WAIT_MS,
      fetch: opts.fetch ?? globalThis.fetch.bind(globalThis),
    };
    // The address goes to the start only when it was given here: else the start finds it as `Unbrowse.start` does, from
    // the home and port it's given, then UNBROWSE_NODE.
    const { autoStart, baseUrl, ...rest } = opts;
    this.autoStart = autoStart ? { ...rest, ...(baseUrl && { baseUrl }), ...(typeof autoStart === "object" ? autoStart : {}) } : null;
  }

  /**
   * Node.js only. The node on this machine, started when none is running: the `unbrowse-node` program the package
   * brought (or `UNBROWSE_BIN`'s, or `program`), with no window, waited for until it answers, and an agent token read
   * from it when none is given. No browser is needed: the node serves search, calls and whoami without one. `close()`
   * stops a node this started and leaves one that was running already. Without a node program, it says how to get one.
   * A node that goes away later is brought back as `autoStart` does.
   */
  static async start(opts: StartOptions = {}): Promise<UnbrowseNode> {
    const found = await (await starter()).findOrStart(opts);
    const node = new UnbrowseNode({ ...opts, baseUrl: found.baseUrl, token: found.token });
    node.useFound(found);
    node.autoStart = opts;
    return node;
  }

  /** The node's address. Setting it sends the next request there. */
  get baseUrl(): string {
    return this.conn.baseUrl;
  }

  set baseUrl(url: string) {
    this.conn = { ...this.conn, baseUrl: trimBase(url) };
    this.caps = null;
  }

  /** Sends to the node `findOrStart` found or started, with its token, and stops its process on `close()`. */
  private useFound(found: Found) {
    this.conn = { ...this.conn, baseUrl: trimBase(found.baseUrl), token: found.token };
    this.started = found.started;
    this.found = true;
    this.caps = null;
  }

  /**
   * Stops the node this client started (`start`, `autoStart`); a node that was running already is left running. A
   * start still running finishes first, so its node is stopped too. A later request starts the node again, as the
   * first one did.
   */
  async close(): Promise<void> {
    await this.starting?.catch(() => {});
    const s = this.started;
    this.started = null;
    this.found = false;
    if (s) await s.stop();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }

  /**
   * Finds the node, when `autoStart` says to: the first time a request needs it, and again once it has gone. A node
   * this client started is known gone by its process, so the request waits for the next one. One started elsewhere
   * shows only as a request that couldn't reach it (`request`), which is answered as it failed: it may have been a
   * write, and the node that takes the next request is a new one.
   */
  private async ensureStarted(): Promise<void> {
    if (!this.autoStart || (this.found && !this.started?.exited())) return;
    this.starting ??= (async () => {
      // Its process has gone; this takes it off the list of what ends with the script.
      await this.started?.stop();
      this.started = null;
      // A token given in the options goes with it; one in the environment is for findOrStart to weigh (it may be another node's).
      const opts: StartOptions = { ...this.autoStart, fetch: this.conn.fetch };
      this.useFound(await (await starter()).findOrStart(opts));
    })().finally(() => {
      this.starting = null;
    });
    await this.starting;
  }

  /** @internal One request to the node, with this client's token, answering what the node sends as `T`. */
  async request<T = unknown>(method: "GET" | "POST", path: string, body?: unknown, signal?: AbortSignal, timeoutMs?: number): Promise<T> {
    await this.ensureStarted();
    if (!this.conn.token) throw noAgentToken();
    try {
      return await send<T>(this.conn, method, path, { body, signal, timeoutMs });
    } catch (e) {
      if ((e as { code?: unknown }).code === "unreachable" && !this.started) this.found = false;
      throw e;
    }
  }

  /**
   * @internal One agent primitive, as its `/v1` route takes it, answering the node's wire record. The framework tools
   * call through here too, so what holds for `do` holds for theirs: `browser: "never"` is never sent to a node that
   * can't keep it.
   */
  async primitive<P extends keyof AgentPrimitives>(tool: P, args: PrimitiveArgs<P>, signal?: AbortSignal, timeoutMs?: number): Promise<PrimitiveResult<P>> {
    if (tool === "unbrowse_do" && (args as { browser?: unknown }).browser === "never") await this.requireBrowserOption();
    const req = primitiveRequest(tool, args);
    const answer = await this.request<PrimitiveResult<P> | undefined>(req.method, req.path, req.body, signal, timeoutMs);
    // Every primitive answers a record; nothing at all came from something else on the node's address.
    if (answer === undefined || answer === null) throw errorFor(`the node answered ${tool} with nothing`, 0, "unsupported");
    return answer;
  }

  /** Throws unless the node takes `do`'s `browser` option: one from before it reads past it and may open its browser. */
  private async requireBrowserOption(): Promise<void> {
    this.caps ??= this.capabilities().catch((e) => {
      this.caps = null;
      throw e;
    });
    if (!(await this.caps).browserOption) {
      throw errorFor("this node is from before do's browser option, so it can't keep a call off its browser: update the node, or leave browser unset", 0, "unsupported");
    }
  }

  /** Which agent key this client holds, and the node it's live on. A cheap way to check the setup. */
  async whoami(): Promise<Whoami> {
    const r = await this.primitive("unbrowse_whoami", {});
    return {
      agent: r.agent,
      address: r.address,
      node: r.node,
      ...(r.browser !== undefined && { browser: r.browser }),
      ...(typeof r.browser_fetch === "boolean" && { browserFetch: r.browser_fetch }),
    };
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
   * The node's record as it sends it, in its snake case.
   */
  async candidates(): Promise<W.Candidates> {
    return this.primitive("unbrowse_verify_candidates", {});
  }

  /** Stakes `amount` UNB of the owner's bond on `route` and checks it through `entry`; `amount` 0 takes it off. */
  async verify(route: string, entry: string, amount: number): Promise<W.Verified> {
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
    const r = await this.primitive("unbrowse_do", { goal, url: opts.url ?? "", ...doArgs(opts, this.session) }, opts.signal);
    // One url asked is never answered as several pages.
    if (r.how === "pages") throw errorFor("the node answered several pages to one", 0, "unsupported");
    const routeFailed = toFailure(r.route_failed);
    if (r.how === "browse") return { how: "browse", site: r.site ?? "", page: r.page ?? "", why: r.why ?? "", next: r.next ?? "", routeFailed, ...toNetworkNotes(r) };
    if (r.how === "network") {
      const e = r.entry;
      const entry = {
        id: String(e?.id ?? ""),
        contributor: e?.contributor ?? "",
        fee: Number(e?.fee ?? 0),
        listedAs: { site: e?.listed_as?.site ?? "", what: e?.listed_as?.what ?? "" },
        ...(e?.reputation && { reputation: toReputation(e.reputation) }),
      };
      return { how: "network", entry, result: toCall<T>(r.result), routeFailed, ...(r.explored === true && { explored: true }) };
    }
    // Called or learned: a route, and the call's answer. Anything else is a way the node answers that this client
    // doesn't know yet, said as such rather than read as a call.
    if ((r.how !== "called" && r.how !== "learned") || !r.route) throw errorFor(`the node answered do with how: ${String(r.how)}, which this client can't read: update it`, 0, "unsupported");
    return {
      how: r.how,
      route: toRoute(r.route),
      result: toCall<T>(r.result),
      pickedBy: str(r.picked_by),
      routeFailed,
      ...toNetworkNotes(r),
    };
  }

  /**
   * Several pages at once, each done as `do` does one url, side by side on the node. Within a site its first page goes
   * first, so a route learned there answers the site's other pages (another coin's, item's or user's) in one call
   * each. Each answer is cut to how it went, its time and its data; a page that needs clicks or typing says so
   * (`how: "browse"`) and isn't opened: ask `do` for it alone. At most 100 pages.
   */
  async doPages<T = Json>(goal: string, pages: PageAsk[], opts: DoPagesOptions = {}): Promise<PagesResult<T>> {
    const asked = pages.map((p) => (typeof p === "string" ? { url: p } : { url: p.url, ...(p.goal && { goal: p.goal }), ...(p.inputs && { inputs: inputStrings(p.inputs) }) }));
    const r = await this.primitive("unbrowse_do", { goal, pages: asked, ...doArgs(opts, this.session) }, opts.signal);
    if (r.how !== "pages") throw errorFor("this node is from before do's pages: update it, or ask for each page with do", 0, "unsupported");
    return {
      ms: r.ms,
      count: r.count,
      pages: r.pages.map((p) => ({
        url: p.url,
        how: p.how,
        ms: p.ms,
        ok: p.ok,
        routeId: p.route_id ?? null,
        data: (p.data ?? null) as T | null,
        error: p.error ?? null,
        why: p.why ?? null,
        routeFailed: toFailure(p.route_failed),
        truncated: toTruncated(p.truncated),
      })),
      fields: Object.fromEntries(Object.entries(r.fields).map(([id, f]) => [id, f.map(toField)])),
      pending: r.pending ?? [],
    };
  }

  /**
   * Call a route and get the site's answer. Inputs go by the names in the route's `inputs`; values are sent as
   * strings. A call that doesn't pass resolves with `ok: false` rather than throwing: read `retry` before you run a
   * write again. Nothing waits for the owner; a network route whose fee is over the owner's per-fetch maximum is
   * refused (`payment_required`), naming both.
   */
  async call<T = Json>(routeId: string, inputs: Record<string, string | number | boolean> = {}, opts: CallOptions = {}): Promise<CallResult<T>> {
    const args = { route_id: routeId, inputs: inputStrings(inputs), ...(opts.fields?.length && { fields: opts.fields }) };
    return toCall<T>(await this.primitive("unbrowse_call", args, opts.signal));
  }

  /**
   * What an `unbrowse://` link names: a site's routes, or one route, as the network lists them and the chain proves
   * them. Nothing is called or paid; `call` a route by its id afterwards. A link that isn't one is refused.
   */
  async open(link: string): Promise<LinkPreview> {
    const r = await this.primitive("unbrowse_open", { link });
    return {
      link: r.link,
      site: r.site,
      ...(r.entry && { entry: r.entry }),
      routes: (r.routes ?? []).map(toRoute),
      ...(r.unavailable && { unavailable: r.unavailable }),
    };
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
    return {
      report: x.report,
      issue: str(x.issue),
      newIssue: x.new_issue === true,
      why: str(x.why),
      fingerprint: x.fingerprint ?? "",
      scrubbed: x.scrubbed ?? {},
      contents: (x.contents ?? null) as Json,
    };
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
    // A judgment names no bounty, so the node answers with the route as it now stands, never a bounty's answer.
    if (!("route" in x)) throw errorFor("the node answered a judgment as a bounty's", 0, "unsupported");
    return {
      route: toRoute(x.route),
      wrongPages: (x.judged?.wrong_pages ?? []).map((w) => ({ page: w.page, why: w.why })),
      named: x.judged?.named === true,
      fields: x.judged?.fields ?? [],
      writes: x.judged?.writes === true,
      next: x.next ?? "",
    };
  }

  /**
   * Answer what a call's `bounties` asked (spec §88), once each. `intent` (an `intent_id` from `bounties.judge`) with
   * `right`: this route does that bounty's intent, and the node reports it for the bounty, free. `bounty` and `report`
   * (from `bounties.release` or `bounties.owed`) with `right`: the reported route's answer does your owner's bounty, and
   * your next paid call to the entry names it, so the bounty is released to the builder once that call is claimed (spec
   * §84): call the entry once more. `wrong` declines that report.
   */
  async answerBounty(a: { routeId: string; verdict: "right" | "wrong"; intent?: string; bounty?: number; report?: number }, opts: { signal?: AbortSignal } = {}): Promise<W.BountyAnswer> {
    const args = { route_id: a.routeId, verdict: a.verdict, intent: a.intent, bounty: a.bounty, report: a.report };
    const x = await this.primitive("unbrowse_judge", args, opts.signal);
    if (!("answered" in x)) throw errorFor("the node answered a bounty's answer as a judgment: is it from before bounties?", 0, "unsupported");
    return x;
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
    return {
      site: r.site ?? "",
      output: r.output ?? "",
      learned: (r.learned ?? []).map(toLearned),
      routeForGoal: r.route_for_goal ? toLearned(r.route_for_goal) : null,
      note: str(r.note),
      owner: r.owner === "done" || r.owner === "declined" || r.owner === "no_answer" ? r.owner : null,
      url: str(r.url),
      needsOwner: r.needs_owner === true,
      next: Array.isArray(r.next) ? r.next.filter((x: unknown): x is string => typeof x === "string") : null,
    };
  }

  /**
   * The node as an MCP server (Streamable HTTP), for agent frameworks that take one: every agent tool the node serves
   * (`unbrowse_do`, `unbrowse_browse`, `unbrowse_search`, `unbrowse_call` and the rest). Carries the token: keep it out
   * of logs. With `autoStart` and no token given, make a request first, so the node is started and its token read.
   */
  mcpServer(): { type: "http"; url: string; headers: Record<string, string> } {
    if (!this.conn.token) throw noAgentToken();
    return { type: "http", url: `${this.baseUrl}/mcp`, headers: { Authorization: `Bearer ${this.conn.token}` } };
  }
}
