import { errorFor, type UnbrowseError } from "./errors.js";
import { EventStream } from "./events.js";
import { OwnerCommands, type BountyDone, type OwnerArgs, type OwnerCommandTypes, type OwnerResult } from "./generated.js";
import { OWNER_TOKEN_ENV, send, sendForBlob, transportFor, type TokenSource, type Transport } from "./http.js";
import { warnIgnored } from "./legacy.js";
import type { NewAgent, PasskeyArmed, Pricing, Settings, VaultLogin } from "./owner-types.js";

export type UnbrowseOwnerOptions = {
  /**
   * The owner's token. The node writes a fresh one to `~/.unbrowse/owner.token` (mode 0600) every start; read it with
   * `ownerToken()` from `unbrowse/local`, or pass `() => ownerToken()` to read it for each request, so the client
   * (and its live events) carries on after the node restarts. Defaults to `UNBROWSE_OWNER_TOKEN`. Leave it out when a
   * proxy in front of the node adds it (a page served beside the node: pass `baseUrl: ""`).
   */
  token?: TokenSource;
  /** The node's address. Defaults to `UNBROWSE_NODE`, then http://127.0.0.1:7788. `""` sends to the page's own origin. */
  baseUrl?: string;
  /** Per-request timeout. Defaults to 330 s: a call the owner runs may heal by walking the site again. */
  timeoutMs?: number;
  fetch?: typeof globalThis.fetch;
};

/** A new agent key: its name, how many days it lives, and its cap, the most it spends an epoch, in USDC. */
export type NewAgentKey = {
  name: string;
  days: number;
  /** @deprecated Ignored and not sent: no call waits for the owner. */
  approvalUsd?: number;
} & (
  | { capUsdc: number }
  | {
      /** @deprecated The same cap, named before fees were USDC: use `capUsdc` (legacy.ts). */
      capUnb: number;
    }
);

/** A login to save: `derived` makes its password from the root key and needs none; `stored` keeps the one given. */
export type VaultLoginInput = { site: string; account: string; kind: "derived" | "stored"; password?: string };

/** The node's one fee for all its routes, in USDC, and the band demand may move it in when `auto`. */
export type PricingInput = { fee: number; auto: boolean; floor: number; ceiling: number };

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
  private transport: Transport;

  constructor(opts: UnbrowseOwnerOptions = {}) {
    super();
    this.transport = transportFor(opts, OWNER_TOKEN_ENV);
  }

  /** The node's address: every request goes here. */
  get baseUrl(): string {
    return this.transport.baseUrl;
  }

  /**
   * Any owner command by name, with its arguments as the node takes them: `command("activity", { limit: 50 })`. A
   * command the node lists is typed by its own arguments and answer; any other name answers `unknown` (or the `T` given).
   */
  command<C extends keyof OwnerCommandTypes>(cmd: C, args?: OwnerArgs<C>, opts?: { signal?: AbortSignal }): Promise<OwnerResult<C>>;
  command<T = unknown>(cmd: string, args?: Record<string, unknown>, opts?: { signal?: AbortSignal }): Promise<T>;
  command<T = unknown>(cmd: string, args: Record<string, unknown> = {}, opts: { signal?: AbortSignal } = {}): Promise<T> {
    return send<T>(this.transport, "POST", `/owner/${encodeURIComponent(cmd)}`, { body: args, signal: opts.signal });
  }

  /** The node's live events. One connection per stream: share it. */
  events(opts: { onError?: (e: UnbrowseError) => void } = {}): EventStream {
    return new EventStream(this.transport, opts.onError);
  }

  /** The latest picture of a walk as a JPEG; the newest walk's when `walk` is left out. */
  async frame(walk = "", opts: { signal?: AbortSignal } = {}): Promise<Blob> {
    return sendForBlob(this.transport, "GET", `/owner/frame?walk=${encodeURIComponent(walk)}`, { signal: opts.signal });
  }

  /** This node's own address alone: where to send it gas (`identity`). */
  async address(): Promise<string> {
    return (await this.identity()).address;
  }

  /**
   * Set the most the node pays, in USDC, to fetch one route another contributor lists (a sum, zero or more; 0 uses
   * only free routes and the node's own). Agents spend up to it on their own; nothing asks the owner. The node keeps
   * settings whole, so this reads them and sends them back with the maximum changed: a change made elsewhere between
   * the two is overwritten.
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
  createAgent(key: NewAgentKey): Promise<NewAgent>;
  /** @deprecated Pass one `NewAgentKey`: `createAgent({ name, capUsdc, days })` (legacy.ts). */
  createAgent(name: string, capUsdc: number, days: number): Promise<NewAgent>;
  createAgent(...args: [NewAgentKey] | [string, number, number]): Promise<NewAgent> {
    const key: NewAgentKey = args.length === 1 ? args[0] : { name: args[0], capUsdc: args[1], days: args[2] };
    const cap = "capUsdc" in key ? key.capUsdc : key.capUnb;
    if (key.approvalUsd !== undefined) warnIgnored("approvalUsd", "no call waits for the owner; the key's cap is capUsdc");
    // The cap goes under its old name too (`cap_unb`), the one a node before 13.7.0 reads (legacy.ts).
    return super.createAgent(key.name, cap, key.days, cap);
  }

  /** Save a login. `derived` makes its password from the root key and needs none; `stored` keeps the one given. */
  vaultAdd(login: VaultLoginInput): Promise<VaultLogin>;
  /** @deprecated Pass one `VaultLoginInput`: `vaultAdd({ site, account, kind, password? })` (legacy.ts). */
  vaultAdd(site: string, account: string, kind: "derived" | "stored", password?: string | null): Promise<VaultLogin>;
  vaultAdd(...args: [VaultLoginInput] | [string, string, "derived" | "stored", (string | null)?]): Promise<VaultLogin> {
    const login: VaultLoginInput = args.length === 1 ? args[0] : { site: args[0], account: args[1], kind: args[2], password: args[3] ?? undefined };
    return super.vaultAdd(login.site, login.account, login.kind, login.password ?? null);
  }

  /** The node's one fee for all its routes, in USDC, and whether demand may move it between `floor` and `ceiling`. */
  setPricing(pricing: PricingInput): Promise<Pricing>;
  /** @deprecated Pass one `PricingInput`: `setPricing({ fee, auto, floor, ceiling })` (legacy.ts). */
  setPricing(fee: number, auto: boolean, floor: number, ceiling: number): Promise<Pricing>;
  setPricing(...args: [PricingInput] | [number, boolean, number, number]): Promise<Pricing> {
    const p: PricingInput = args.length === 1 ? args[0] : { fee: args[0], auto: args[1], floor: args[2], ceiling: args[3] };
    return super.setPricing(p.fee, p.auto, p.floor, p.ceiling);
  }

  /**
   * Keep the next passkey `site` makes, for `minutes`: in the node's own browser for the site, or in another one the
   * node reaches over DevTools at `cdp`. The browser must be signed in to the site; its own "add a passkey" flow does
   * the rest.
   */
  passkeyEnrol(site: string, opts?: { cdp?: string; minutes?: number }): Promise<PasskeyArmed>;
  /** @deprecated Pass `{ cdp?, minutes? }`: `passkeyEnrol(site, { minutes })` (legacy.ts). */
  passkeyEnrol(site: string, cdp?: string | null, minutes?: number | null): Promise<PasskeyArmed>;
  passkeyEnrol(site: string, opts?: string | null | { cdp?: string; minutes?: number }, minutes?: number | null): Promise<PasskeyArmed> {
    const o = opts !== null && typeof opts === "object" ? opts : { cdp: opts ?? undefined, minutes: minutes ?? undefined };
    return super.passkeyEnrol(site, o.cdp ?? null, o.minutes ?? null);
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
