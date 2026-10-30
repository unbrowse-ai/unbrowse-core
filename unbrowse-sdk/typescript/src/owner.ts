import { DEFAULT_NODE, UnbrowseError, errorFor, env, send, trimBase, type Line } from "./http.js";
import type {
  Activity,
  Agent,
  AgentSpend,
  BoardRow,
  ChainStatus,
  Funding,
  Identity,
  LinkStart,
  OwnerLink,
  KeptRoute,
  NewAgent,
  NodeInfo,
  OwnerCallResult,
  OwnerEvents,
  PasskeyArmed,
  Passkeys,
  Browsers,
  Hands,
  HandsInput,
  HandsPage,
  Pricing,
  RouteChain,
  Session,
  Settings,
  ShareStatus,
  Site,
  Restored,
  UpdateStatus,
  VaultImport,
  VaultLogin,
  Wallet,
} from "./owner-types.js";

/** A call the owner runs may heal by walking the site again: it can take minutes. */
const DEFAULT_TIMEOUT_MS = 330_000;

export type UnbrowseOwnerOptions = {
  /**
   * The owner's token. The node writes a fresh one to `~/.unbrowse/owner.token` (mode 0600) every start; read it with
   * `ownerToken()` from `unbrowse/local`. Defaults to `UNBROWSE_OWNER_TOKEN`. Leave it out when a proxy in front
   * of the node adds it (a page served beside the node: pass `baseUrl: ""`).
   */
  token?: string;
  /** The node's address. Defaults to `UNBROWSE_NODE`, then http://127.0.0.1:7788. `""` sends to the page's own origin. */
  baseUrl?: string;
  /** Per-request timeout. Defaults to 330 s. */
  timeoutMs?: number;
  fetch?: typeof globalThis.fetch;
};

type Listener = (payload: any) => void;

/**
 * The node's live events over `GET /owner/events` (server-sent events), on one connection that comes back by itself
 * when the node restarts. Each (re)connect fires `open`: refetch what you show then, since events sent while the line
 * was down are gone.
 */
export class EventStream {
  private listeners = new Map<string, Set<Listener>>();
  private stop = new AbortController();

  constructor(
    private line: Line,
    private onError?: (e: UnbrowseError) => void,
  ) {
    void this.loop();
  }

  /** Listen for one event. Returns the function that stops listening. */
  on<K extends keyof OwnerEvents>(name: K, fn: (payload: OwnerEvents[K]) => void): () => void;
  on(name: string, fn: (payload: unknown) => void): () => void;
  on(name: string, fn: Listener): () => void {
    let set = this.listeners.get(name);
    if (!set) this.listeners.set(name, (set = new Set()));
    set.add(fn);
    return () => void set.delete(fn);
  }

  /** Close the connection for good. */
  close(): void {
    this.stop.abort();
    this.listeners.clear();
  }

  get closed(): boolean {
    return this.stop.signal.aborted;
  }

  private emit(name: string, payload: unknown) {
    for (const fn of [...(this.listeners.get(name) ?? [])]) {
      try {
        fn(payload);
      } catch (e) {
        // One listener's failure is its own: the stream and the other listeners carry on. A browser reports it as
        // it would any page error; elsewhere it is logged, never rethrown, since an uncaught error ends a Node process.
        const report = (globalThis as { reportError?: (e: unknown) => void }).reportError;
        if (report) report(e);
        else console.error(e);
      }
    }
  }

  private async loop() {
    let wait = 500;
    while (!this.closed) {
      try {
        const res: Response = await send(this.line, "GET", "/owner/events", { raw: true, accept: "text/event-stream", signal: this.stop.signal, timeoutMs: 0 });
        if (!res.body) throw errorFor("the node's event stream had no body", 0, "unreachable");
        wait = 500;
        this.emit("open", null);
        await this.read(res.body);
      } catch (e) {
        if (this.closed) return;
        this.onError?.(e instanceof UnbrowseError ? e : errorFor(`the node's event stream broke: ${(e as Error).message}`, 0, "unreachable"));
      }
      if (this.closed) return;
      await new Promise((r) => setTimeout(r, wait));
      wait = Math.min(wait * 2, 10_000);
    }
  }

  private async read(body: ReadableStream<Uint8Array>) {
    const reader = body.getReader();
    const decoder = new TextDecoder();
    let buf = "";
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) return;
        buf += decoder.decode(value, { stream: true }).replace(/\r\n?/g, "\n");
        let end: number;
        while ((end = buf.indexOf("\n\n")) >= 0) {
          this.dispatch(buf.slice(0, end));
          buf = buf.slice(end + 2);
        }
      }
    } finally {
      reader.releaseLock();
    }
  }

  private dispatch(block: string) {
    let name = "message";
    const data: string[] = [];
    for (const line of block.split("\n")) {
      if (!line || line.startsWith(":")) continue;
      const colon = line.indexOf(":");
      const field = colon < 0 ? line : line.slice(0, colon);
      let value = colon < 0 ? "" : line.slice(colon + 1);
      if (value.startsWith(" ")) value = value.slice(1);
      if (field === "event") name = value;
      else if (field === "data") data.push(value);
    }
    if (!data.length) return;
    const raw = data.join("\n");
    let payload: unknown = raw;
    try {
      payload = JSON.parse(raw);
    } catch {
      // Not JSON: passed on as text.
    }
    this.emit(name, payload);
  }
}

/**
 * The node as its owner sees it: everything the Unbrowse window does, over `POST /owner/{command}`. Routes, agent
 * keys, the vault, settings (the per-fetch maximum agents spend up to among them), the wallet and the chain. Records come back in the node's own snake
 * case, ready to send back (`saveSettings(settings)`).
 *
 * The owner's token can do anything on the node, the vault included. Keep it on this machine.
 */
export class UnbrowseOwner {
  readonly baseUrl: string;
  private line: Line;

  constructor(opts: UnbrowseOwnerOptions = {}) {
    this.baseUrl = trimBase(opts.baseUrl ?? env("UNBROWSE_NODE") ?? DEFAULT_NODE);
    this.line = {
      baseUrl: this.baseUrl,
      token: opts.token ?? env("UNBROWSE_OWNER_TOKEN"),
      timeoutMs: opts.timeoutMs ?? DEFAULT_TIMEOUT_MS,
      fetch: opts.fetch ?? globalThis.fetch.bind(globalThis),
    };
  }

  /** Any owner command by name, with its arguments as the node takes them: `command("activity", { limit: 50 })`. */
  command<T = unknown>(cmd: string, args: Record<string, unknown> = {}, opts: { signal?: AbortSignal } = {}): Promise<T> {
    return send(this.line, "POST", `/owner/${encodeURIComponent(cmd)}`, { body: args, signal: opts.signal });
  }

  /** The node's live events. One connection per stream: share it. */
  events(opts: { onError?: (e: UnbrowseError) => void } = {}): EventStream {
    return new EventStream(this.line, opts.onError);
  }

  /** The latest picture of a walk as a JPEG; the newest walk's when `walk` is left out. */
  async frame(walk = "", opts: { signal?: AbortSignal } = {}): Promise<Blob> {
    const res: Response = await send(this.line, "GET", `/owner/frame?walk=${encodeURIComponent(walk)}`, { raw: true, signal: opts.signal });
    return res.blob();
  }

  // ---- the node ----

  /** This node's own address, the key that signs its writes and pays their gas, and whether this run made it. It
   *  answers whether or not Settlement is deployed. A node still waiting for Keychain access answers `unavailable`. */
  identity(): Promise<Identity> {
    return this.command("identity");
  }

  /** This node's own address alone: where to send it gas (`identity`). */
  async address(): Promise<string> {
    return (await this.identity()).address;
  }

  /** The owner's wallet this node is linked to, if any, and whether a sign-in is under way. */
  linkStatus(): Promise<OwnerLink> {
    return this.command("link_status");
  }

  /** Opens the website's sign-in in the owner's browser; the node links the wallet once the owner signs there. */
  linkStart(): Promise<LinkStart> {
    return this.command("link_start");
  }

  /** Forgets the owner's signature. The wallet itself is untouched. */
  unlink(): Promise<Record<string, never>> {
    return this.command("unlink");
  }

  nodeInfo(): Promise<NodeInfo> {
    return this.command("node_info");
  }

  settings(): Promise<Settings> {
    return this.command("settings");
  }

  saveSettings(settings: Settings): Promise<Settings> {
    return this.command("save_settings", { settings });
  }

  /**
   * Set the most the node pays, in USDC, to fetch one route another contributor lists (a sum, zero or more; 0 uses
   * only free routes and the node's own). Agents spend up to it on their own; nothing asks the owner.
   */
  async setMaxFetch(usdc: number): Promise<Settings> {
    const settings = await this.settings();
    return this.saveSettings({ ...settings, max_fetch_usdc: usdc });
  }

  /** The browser the node walks and browses in, and the Chromium browsers on this Mac it could use instead. */
  browsers(): Promise<Browsers> {
    return this.command("browsers");
  }

  /**
   * Use one of the browsers `browsers()` found, by its `path`; null lets the node pick again. A browser already
   * running keeps going; the next one the node starts is the new choice.
   */
  chooseBrowser(path: string | null): Promise<Browsers> {
    return this.command("choose_browser", { path });
  }

  /** Download Chrome for Testing for the node. It runs on the node; a `browser` event says when it ends. */
  downloadBrowser(): Promise<Browsers> {
    return this.command("download_browser");
  }

  /** The node's own updates: the version running, the newest out, one waiting to restart into. */
  updateStatus(): Promise<UpdateStatus> {
    return this.command("update_status");
  }

  /** What happened on the node, newest first. */
  activity(limit?: number): Promise<Activity[]> {
    return this.command("activity", limit === undefined ? {} : { limit });
  }

  // ---- routes and sites ----

  routes(): Promise<KeptRoute[]> {
    return this.command("routes");
  }

  deleteRoute(id: string): Promise<void> {
    return this.command("delete_route", { id });
  }

  /** Run a route as the owner: no fee. */
  callRoute(id: string, inputs: Record<string, string> = {}): Promise<OwnerCallResult> {
    return this.command("call_route", { id, inputs });
  }

  sites(): Promise<Site[]> {
    return this.command("sites");
  }

  sessions(): Promise<Session[]> {
    return this.command("sessions");
  }

  /** Drop a site's kept session: its next call walks the site again. */
  forgetSession(host: string): Promise<void> {
    return this.command("forget_session", { host });
  }

  /** Take a site's cookies from the browser the node uses into the node's session for it. How many it kept. */
  importSession(host: string): Promise<{ cookies: number }> {
    return this.command("import_session", { host });
  }

  // ---- agents ----

  agents(): Promise<Agent[]> {
    return this.command("agents_list");
  }

  /**
   * Make an agent key. `setup` carries its token and is shown once: hand it to the agent, then let it go. What the key
   * may spend an epoch is its cap, in USDC; what the node pays for one fetch is the owner's maximum (`setMaxFetch`).
   */
  createAgent(key: {
    name: string;
    /** The most the key spends an epoch, in USDC. */
    capUsdc?: number;
    /** @deprecated The same cap, named before fees were USDC: use `capUsdc`. */
    capUnb?: number;
    days: number;
    /** @deprecated Ignored and not sent: no call waits for the owner. */ approvalUsd?: number;
  }): Promise<NewAgent> {
    // The node's own name for the cap is `cap_unb`; the amount is USDC.
    return this.command("agent_create", { name: key.name, cap_unb: key.capUsdc ?? key.capUnb, days: key.days });
  }

  revokeAgent(index: number): Promise<Agent> {
    return this.command("agent_revoke", { index });
  }

  agentsSpend(): Promise<AgentSpend[]> {
    return this.command("agents_spend");
  }

  // ---- the vault ----

  vaultList(): Promise<VaultLogin[]> {
    return this.command("vault_list");
  }

  /** Save a login. `derived` makes its password from the root key and needs none; `stored` keeps the one given. */
  vaultAdd(login: { site: string; account: string; kind: "derived" | "stored"; password?: string }): Promise<VaultLogin> {
    return this.command("vault_add", { site: login.site, account: login.account, kind: login.kind, password: login.password ?? null });
  }

  vaultRemove(site: string, account: string): Promise<void> {
    return this.command("vault_remove", { site, account });
  }

  /** A login's password, in the clear. */
  vaultReveal(site: string, account: string): Promise<string> {
    return this.command("vault_reveal", { site, account });
  }

  vaultRotate(site: string, account: string): Promise<VaultLogin> {
    return this.command("vault_rotate", { site, account });
  }

  /**
   * Import the CSV a browser or a password manager exported (Chrome, Edge, Firefox, Safari, 1Password, Bitwarden,
   * LastPass, Dashlane, KeePass, or any with columns for the address, username and password). Each login goes into
   * the Keychain as a stored login; one the vault already has keeps the vault's password.
   */
  vaultImport(csv: string): Promise<VaultImport> {
    return this.command("vault_import", { csv });
  }

  /**
   * Keep a login's one-time code key: the `otpauth://` address or the secret the site showed when two-step sign-in
   * was turned on. Agents then fill `vault:code:<site>:<account>` and the node types the code; no one reads it.
   */
  vaultCode(site: string, account: string, key: string): Promise<VaultLogin> {
    return this.command("vault_code", { site, account, key });
  }

  // ---- the recovery phrase ----

  /** The root key as 24 words, to write down and keep off this machine. Everything the node has is made from it. */
  walletPhrase(): Promise<string> {
    return this.command("wallet_phrase");
  }

  /** Bring back the root key its 24 words write out. The key it replaces is kept in the Keychain, never dropped. */
  walletRestore(words: string): Promise<Restored> {
    return this.command("wallet_restore", { words });
  }

  // ---- the chain and the wallet ----

  chainStatus(): Promise<ChainStatus> {
    return this.command("chain_status");
  }

  wallet(): Promise<Wallet> {
    return this.command("wallet");
  }

  /**
   * Mint test tokens to the owner: `amount` of test USDC and of test UNB on the devnet; on a live network only the
   * tokens this node's owner deployed. Returns the transaction.
   */
  faucet(amount: number): Promise<string> {
    return this.command("faucet", { amount });
  }

  /** Move `amount` USDC from the wallet into the agents' deposit in Settlement. Returns the transaction. */
  deposit(amount: number): Promise<string> {
    return this.command("deposit", { amount });
  }

  /** Ask to take `amount` USDC out of the deposit: `withdraw()` completes it two epochs later. */
  requestWithdraw(amount: number): Promise<string> {
    return this.command("request_withdraw", { amount });
  }

  /** Complete a withdrawal whose two epochs have passed. */
  withdraw(): Promise<string> {
    return this.command("withdraw");
  }

  /** Withdraw every vested earning to the wallet, in USDC. The transaction, or `""` when nothing had vested. */
  withdrawVested(): Promise<string> {
    return this.command("withdraw_vested");
  }

  /** Post `amount` UNB from the wallet to the wallet's one entry bond. Optional: claims fill it by themselves. */
  postBond(amount: number): Promise<string> {
    return this.command("post_bond", { amount });
  }

  /** Ask to take `amount` UNB of bond above its target out: `unbond()` completes it after the unbonding period. */
  requestUnbond(amount: number): Promise<string> {
    return this.command("request_unbond", { amount });
  }

  /** Complete an unbonding whose period has passed: the UNB comes back to the wallet. */
  unbond(): Promise<string> {
    return this.command("unbond");
  }

  /** Devnet only: move the chain's clock one epoch forward. */
  advanceDay(): Promise<void> {
    return this.command("advance_day");
  }

  /** List a route on the network, so other nodes' agents can call it for its fee. */
  listRoute(id: string): Promise<KeptRoute> {
    return this.command("list_route", { id });
  }

  delistRoute(id: string): Promise<KeptRoute> {
    return this.command("delist_route", { id });
  }

  /** Which routes the node lists by itself, today's listings against the cap, and where each route stands. */
  shareStatus(): Promise<ShareStatus> {
    return this.command("share_status");
  }

  /** Shares one route (even one delisted before), or keeps it off the network, delisting it if it is listed. */
  shareRoute(id: string, on: boolean): Promise<KeptRoute> {
    return this.command("share_route", { id, on });
  }

  /** Delists every route this node lists, and keeps each off the network until it is shared again. The ids delisted. */
  delistAll(): Promise<string[]> {
    return this.command("delist_all");
  }

  /** Whether the node needs the sponsored start: on a live chain, what its own key lacks for gas, and where it stands with the sponsor. */
  funding(): Promise<Funding> {
    return this.command("funding");
  }

  holdRoute(id: string, on: boolean): Promise<void> {
    return this.command("hold_route", { id, on });
  }

  /** The node's one fee for all its routes, in USDC, and whether demand may move it between `floor` and `ceiling`. */
  setPricing(pricing: { fee: number; auto: boolean; floor: number; ceiling: number }): Promise<Pricing> {
    return this.command("set_pricing", pricing);
  }

  routesOnChain(): Promise<RouteChain[]> {
    return this.command("routes_on_chain");
  }

  /** Claim what the node's routes earned this epoch and the last. Returns how many claims went through (one per agent key per epoch). */
  claimNow(): Promise<number> {
    return this.command("claim_now");
  }

  board(): Promise<BoardRow[]> {
    return this.command("board");
  }

  // ---- passkeys ----

  /** The passkeys the node keeps, whether it makes them, and the sites it never does. */
  passkeys(): Promise<Passkeys> {
    return this.command("passkeys");
  }

  /** Keep passkeys off one site (`never`, the default), or allow them there again. The site, as the node keeps it. */
  passkeyNever(site: string, never = true): Promise<string> {
    return this.command("passkey_never", { site, never });
  }

  /** Delete a kept passkey by its `id`. */
  passkeyRemove(id: string): Promise<string> {
    return this.command("passkey_remove", { id });
  }

  /**
   * Keep the next passkey `site` makes, for `minutes`: in the node's own browser for the site, or in another one the
   * node reaches over DevTools at `cdp`. The browser must be signed in to the site; its own "add a passkey" flow does
   * the rest.
   */
  passkeyEnrol(site: string, opts: { cdp?: string; minutes?: number } = {}): Promise<PasskeyArmed> {
    return this.command("passkey_enrol", { site, cdp: opts.cdp ?? null, minutes: opts.minutes ?? null });
  }

  /** Hold the site's passkeys in a browser the node doesn't run, at DevTools address `cdp`. How many it holds. */
  passkeyUse(site: string, cdp: string): Promise<{ held: number }> {
    return this.command("passkey_use", { site, cdp });
  }

  // ---- the owner's hands on a site's browser ----

  /** The sites' browsers the owner can take over, and the agents' asks waiting on them. */
  hands(): Promise<Hands> {
    return this.command("hands");
  }

  /** Show `site`'s page: its pictures come as `hands_frame` events, fetched with `frame(walk)`. */
  handsWatch(site: string): Promise<HandsPage> {
    return this.command("hands_watch", { site });
  }

  /** Stop the pictures. A page the owner has stays theirs. */
  handsStop(): Promise<void> {
    return this.command("hands_stop");
  }

  /** A click, scroll, text or key on the page. The first click or key takes the page from the agents until `handsGiveBack`. */
  handsInput(site: string, input: HandsInput): Promise<HandsPage> {
    return this.command("hands_input", { site, ...input });
  }

  /** Give the page back: `done` says the owner did what an agent asked, which hears it. */
  handsGiveBack(site: string, done = true): Promise<{ site: string; answered: number }> {
    return this.command("hands_give_back", { site, done });
  }
}
