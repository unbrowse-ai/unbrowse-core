import { errorFor, type UnbrowseError } from "./errors.js";
import { EventStream } from "./events.js";
import { OwnerCommands, type BountyDone } from "./generated.js";
import { send, sendRaw, transportFor, type Transport } from "./http.js";
import type { NewAgent, PasskeyArmed, Pricing, Settings, VaultLogin } from "./owner-types.js";

export type UnbrowseOwnerOptions = {
  /**
   * The owner's token. The node writes a fresh one to `~/.unbrowse/owner.token` (mode 0600) every start; read it with
   * `ownerToken()` from `unbrowse/local`. Defaults to `UNBROWSE_OWNER_TOKEN`. Leave it out when a proxy in front
   * of the node adds it (a page served beside the node: pass `baseUrl: ""`).
   */
  token?: string;
  /** The node's address. Defaults to `UNBROWSE_NODE`, then http://127.0.0.1:7788. `""` sends to the page's own origin. */
  baseUrl?: string;
  /** Per-request timeout. Defaults to 330 s: a call the owner runs may heal by walking the site again. */
  timeoutMs?: number;
  fetch?: typeof globalThis.fetch;
};

/** `bounty.minimum`: a bounty stake is a whole number of this many UNB (spec §80, `Bounties.UNIT`). */
export const BOUNTY_UNIT = 1000;

/**
 * Throws a `BadRequestError` unless `amount` is a whole, positive number of `BOUNTY_UNIT` UNB (1,000, 2,000, …): the
 * stake the bounties take. `bountyPost` checks it before anything is sent.
 */
export function checkBountyAmount(amount: number): void {
  if (!Number.isFinite(amount) || amount <= 0 || !Number.isInteger(amount) || amount % BOUNTY_UNIT !== 0) {
    throw errorFor(`a bounty stake is a whole number of 1,000 UNB (1,000, 2,000, 3,000, …); ${amount} isn't one`, 0, "bad_request");
  }
}

/**
 * The node as its owner sees it: everything the Unbrowse window does, over `POST /owner/{command}`. Routes, agent
 * keys, the vault, settings (the per-fetch maximum agents spend up to among them), the wallet and the chain. Records come back in the node's own snake
 * case, ready to send back (`saveSettings(settings)`).
 *
 * One method per command comes from the node's own list of them (`OwnerCommands`, generated from agent-api.json);
 * this class adds the live events, a walk's picture, and the friendlier forms a few commands keep from before.
 *
 * The owner's token can do anything on the node, the vault included. Keep it on this machine.
 */
export class UnbrowseOwner extends OwnerCommands {
  readonly baseUrl: string;
  private transport: Transport;

  constructor(opts: UnbrowseOwnerOptions = {}) {
    super();
    this.transport = transportFor(opts, "UNBROWSE_OWNER_TOKEN");
    this.baseUrl = this.transport.baseUrl;
  }

  /** Any owner command by name, with its arguments as the node takes them: `command("activity", { limit: 50 })`. */
  command<T = unknown>(cmd: string, args: Record<string, unknown> = {}, opts: { signal?: AbortSignal } = {}): Promise<T> {
    return send<T>(this.transport, "POST", `/owner/${encodeURIComponent(cmd)}`, { body: args, signal: opts.signal });
  }

  /** The node's live events. One connection per stream: share it. */
  events(opts: { onError?: (e: UnbrowseError) => void } = {}): EventStream {
    return new EventStream(this.transport, opts.onError);
  }

  /** The latest picture of a walk as a JPEG; the newest walk's when `walk` is left out. */
  async frame(walk = "", opts: { signal?: AbortSignal } = {}): Promise<Blob> {
    const res = await sendRaw(this.transport, "GET", `/owner/frame?walk=${encodeURIComponent(walk)}`, { signal: opts.signal });
    return res.blob();
  }

  /** This node's own address alone: where to send it gas (`identity`). */
  async address(): Promise<string> {
    return (await this.identity()).address;
  }

  /**
   * Set the most the node pays, in USDC, to fetch one route another contributor lists (a sum, zero or more; 0 uses
   * only free routes and the node's own). Agents spend up to it on their own; nothing asks the owner.
   */
  async setMaxFetch(usdc: number): Promise<Settings> {
    const settings = await this.settings();
    return this.saveSettings({ ...settings, max_fetch_usdc: usdc });
  }

  /**
   * Earn from routes I use (spec §74, §76.1 item 3): `unb` is the budget, the most UNB of the bond the node stakes on
   * the routes its agents pay for, or pick to verify; 0 turns it off. It starts at 0 and has no default: on with no
   * budget is refused, naming the budget, because the node never picks one. The stake is backing: a fraud proof on an
   * entry the agents checked through can take it and mark the wallet (`backing()` lists what it backs, and says so).
   */
  async setAutoStake(unb: number): Promise<Settings> {
    await this.earnFromUse(unb !== 0, unb === 0 ? null : unb);
    return this.settings();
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
  }): Promise<NewAgent>;
  createAgent(name: string, capUsdc: number, days: number): Promise<NewAgent>;
  createAgent(key: string | { name: string; capUsdc?: number; capUnb?: number; days: number }, capUsdc?: number, days?: number): Promise<NewAgent> {
    const [name, cap, d] = typeof key === "string" ? [key, capUsdc as number, days as number] : [key.name, (key.capUsdc ?? key.capUnb) as number, key.days];
    // The cap goes under its old name too (`cap_unb`), the one a node before 13.7.0 reads (legacy.ts).
    return super.createAgent(name, cap, d, cap);
  }

  /** Save a login. `derived` makes its password from the root key and needs none; `stored` keeps the one given. */
  vaultAdd(login: { site: string; account: string; kind: "derived" | "stored"; password?: string }): Promise<VaultLogin>;
  vaultAdd(site: string, account: string, kind: "derived" | "stored", password?: string | null): Promise<VaultLogin>;
  vaultAdd(
    login: string | { site: string; account: string; kind: "derived" | "stored"; password?: string },
    account?: string,
    kind?: "derived" | "stored",
    password?: string | null,
  ): Promise<VaultLogin> {
    if (typeof login === "string") return super.vaultAdd(login, account as string, kind as "derived" | "stored", password);
    return super.vaultAdd(login.site, login.account, login.kind, login.password ?? null);
  }

  /** The node's one fee for all its routes, in USDC, and whether demand may move it between `floor` and `ceiling`. */
  setPricing(pricing: { fee: number; auto: boolean; floor: number; ceiling: number }): Promise<Pricing>;
  setPricing(fee: number, auto: boolean, floor: number, ceiling: number): Promise<Pricing>;
  setPricing(pricing: number | { fee: number; auto: boolean; floor: number; ceiling: number }, auto?: boolean, floor?: number, ceiling?: number): Promise<Pricing> {
    const p = typeof pricing === "number" ? { fee: pricing, auto: auto as boolean, floor: floor as number, ceiling: ceiling as number } : pricing;
    return super.setPricing(p.fee, p.auto, p.floor, p.ceiling);
  }

  /**
   * Keep the next passkey `site` makes, for `minutes`: in the node's own browser for the site, or in another one the
   * node reaches over DevTools at `cdp`. The browser must be signed in to the site; its own "add a passkey" flow does
   * the rest.
   */
  passkeyEnrol(site: string, opts?: { cdp?: string; minutes?: number }): Promise<PasskeyArmed>;
  passkeyEnrol(site: string, cdp?: string | null, minutes?: number | null): Promise<PasskeyArmed>;
  passkeyEnrol(site: string, opts?: string | null | { cdp?: string; minutes?: number }, minutes?: number | null): Promise<PasskeyArmed> {
    if (opts !== null && typeof opts === "object") return super.passkeyEnrol(site, opts.cdp ?? null, opts.minutes ?? null);
    return super.passkeyEnrol(site, opts ?? null, minutes ?? null);
  }

  /**
   * Stake `amount` UNB from the wallet on `intent`, a route that doesn't exist yet ("index facebook"): a whole number of
   * 1,000 UNB, no fee, no deadline. Only you release it, naming the report that answered it, with your own passed paid
   * call to that report's route (`bountyVerify(id, report)`); a declined report never releases. Answer each report within
   * 30 epochs (`bountyVerify`, or `bountyDecline`, which declines through the report named), or anyone may burn it. An
   * amount that isn't whole thousands is refused here, before anything reaches the node.
   */
  async bountyPost(intent: string, amount: number): Promise<BountyDone> {
    checkBountyAmount(amount);
    return super.bountyPost(intent, amount);
  }
}
