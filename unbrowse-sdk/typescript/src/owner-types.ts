// The node's own records, as the owner's commands answer them. These keep the node's snake case: a record the window
// reads is often one it sends back (settings), and it goes back as it came.

import type { Retry } from "./types.js";

export type Identity = { address: string; created: boolean };
/** The owner's wallet, linked to this node by signing in with Privy on the website, and a sign-in being waited on. */
export type OwnerLink = {
  owner: string | null;
  waiting: boolean;
  error: string | null;
  /** The chain the sign-in signed the owner up with the sponsor on, when the node couldn't pay its gas. */
  sponsor?: number | null;
  /** Where the sponsored start stands: the key being set up after the link, set up, or not in time (`error` says why). */
  funds?: "waiting" | "arrived" | "timed_out" | null;
};
/** A sign-in started: the page the node opened in the owner's browser, whether it could open it, and the sponsor asked. */
export type LinkStart = { url: string; opened: boolean; sponsor?: number | null };
/** What the node's key lacks for gas on a live chain, and what the owner is told. */
export type GasShort = { have: number; need: number; why: string; chain_id: number };
/**
 * Where the node stands with the site's sponsor on a live chain: whether its key is set up for sponsored writes, its fee
 * credit (route fees only), the gas budget the sponsor gives and has left for it, and the calls it pays for.
 */
export type SponsorStatus = {
  site: string;
  enabled: boolean;
  delegated: boolean;
  credit_usdc: number | null;
  budget_usdc: number | null;
  budget_left_usdc: number | null;
  writes: number;
  pays_for: string[] | null;
  refused: string | null;
  error: string | null;
};
/**
 * Whether the node needs the sponsored start: `short` is null on the devnet and whenever its own key can pay, and
 * `sponsor` (null on the devnet) says where it stands with the sponsor.
 */
export type Funding = { live: string | null; short: GasShort | null; funds: OwnerLink["funds"]; site: string; sponsor: SponsorStatus | null };
/** Which routes the node lists by itself: those agents keep using, every one, or none. */
export type ShareMode = "used" | "all" | "off";
/** What keeps the node from listing anything now. */
export type ShareBlocked =
  | { kind: "locked" }
  | { kind: "network_off" }
  | { kind: "no_settlement"; error: string }
  | { kind: "no_gas"; have: number; need: number; message: string };
/** Where one route stands for sharing, and why it waits if it does. */
export type ShareStanding =
  | { why: "listed" | "off" | "opted_out" | "not_run_yet" | "queued" }
  | { why: "excluded"; host: string }
  | { why: "not_shareable"; reason: string }
  | { why: "below_threshold"; days: number; runs: number; days_needed: number; runs_needed: number }
  | { why: "cap_reached"; per_day: number }
  | { why: "blocked"; reason: ShareBlocked }
  | { why: "failed"; error: string };
export type ShareRoute = { id: string; site: string; what: string; share: boolean | null; passed: number; days: number } & ShareStanding;
export type ShareStatus = { mode: ShareMode; per_day: number; listed_today: number; blocked: ShareBlocked | null; routes: ShareRoute[] };
export type NodeInfo = { name: string; version: string; api_port: number; dev: boolean };
/** A site the node has walked. */
export type Site = { host: string; walked: number | null };
/** A site's kept session: how many cookies, and when they were last refreshed. */
export type Session = { host: string; cookies: number; updated: number | null };

export type Settings = {
  map_while_browsing: boolean;
  hold_routes: boolean;
  signed_in_calls: boolean;
  paused: boolean;
  api_port: number;
  storage_gb: number;
  excluded: string[];
  /** Which routes the node lists by itself. A node built with no default reads `used`. */
  share_routes?: ShareMode;
  /** Whether the owner has seen, once, that the node shares what it learns and how to stop it. */
  share_notice_seen?: boolean;
  /** The most routes the node lists by itself in a day; unset is the mode's own (5 for `used`, 20 for `all`). */
  list_per_day?: number | null;
  /** Whether calls may follow a public name to an address inside this network (an intranet). Off by default. */
  private_network?: boolean;
  /** The version of TERMS.md and PRIVACY.md the owner accepted; the node joins the peer network only on the current one. */
  terms_accepted?: string | null;
  peer_network?: boolean;
  /**
   * The most the node pays, in USDC, to fetch one route another contributor lists. Agents spend up to it on their own,
   * with nothing to approve; a route that costs more is passed over. 0: only free routes and the node's own. The node
   * reads 0.05 when it isn't set.
   */
  max_fetch_usdc?: number;
  /**
   * On a live chain, what agents pay from that the node keeps topped up, its fee credit and deposit together, from
   * Settlement's USDC the owner holds in its wallet. 0: the node never deposits by itself. The node reads 0.5 when it
   * isn't set.
   */
  deposit_floor_usdc?: number;
  /**
   * Where the deposit's USDC is also the chain's gas, what a top-up always leaves in the wallet for gas, and never less
   * than a full claim batch needs. 0.25 when unset.
   */
  gas_reserve_usdc?: number;
  /**
   * The most of what a batch of receipt lines pays that its gas may cost before the node claims it by itself. Lines too
   * small to be worth it still go once their epoch is over, before their window closes. 0.1 when unset.
   */
  claim_gas_share?: number;
  /** Light mode: the node keeps the bodies it fetched but serves them to no other node. */
  light?: boolean;
  /** Whether the node updates itself when a release is out. */
  auto_update?: boolean;
  /** Whether a site the node signs in to may get a passkey the node keeps, and the sites that never do. */
  passkeys?: boolean;
  passkeys_never?: string[];
  /** The chain the node runs on: `devnet`, or a live network's name. */
  chain?: string;
};

export type KeptRouteInput = { name: string; secret: boolean; default: string | null };
/** A route as the node keeps it: its steps, its record of calls, and its listing on the network. */
export type KeptRoute = {
  id: string;
  site: string;
  what: string;
  method: string;
  path: string;
  root: string;
  inputs: KeptRouteInput[];
  steps: number;
  browser_assisted: boolean;
  write: boolean;
  provisional: boolean;
  learned_at: number;
  stats: { calls: number; passed: number; last_ms: number | null; last_at: number | null; last_error: string | null; pass_days?: number; last_pass_day?: number };
  /** Its entry on the Settlement contract, while this node lists it. The fee is the node's one fee (`wallet().fee`). */
  listing: { entry_id: string; tx: string; listed_at: number; live: boolean } | null;
  /** Learned from the owner's own browsing: it acts as them, so it is theirs alone and never listed. */
  yours?: boolean;
  /** Made from another contributor's listed body: the entry it came from. It runs here, under this node's session. */
  fetched?: FetchedFrom;
  /** The owner's say on sharing this route: unset follows `share_routes`, false keeps it off, true shares it. */
  share?: boolean | null;
};
/** The listing a route made from another contributor's body came from. */
export type FetchedFrom = { entry_id: string; route_id: string; agent_id: string; content_id: string; listed_as: string; fetched_at: number };
export type RouteChain = { id: string; listed: boolean; live: boolean; fee: number; held: boolean };

/** What a route the owner called answered, in the node's words. */
export type OwnerCallResult = { ok: boolean; ms: number; data: unknown; error: string | null; possible_commit: boolean; retry: Retry | null };

export type Activity = {
  at: number;
  who: string;
  site: string;
  what: string;
  kind: string;
  result: string;
  ms: number | null;
  /**
   * The amount that moved, signed: USDC (a fee, a deposit, a claim), except on a `bond` line, where it is UNB. The
   * name is the node's own, from before fees were USDC, and stays so the log's older lines and readers still read.
   */
  unb: number | null;
  tx: string | null;
  note: string | null;
};

/** An agent key. `cap_unb` is its cap an epoch, in USDC (the field's name is the node's, from before fees were USDC). */
export type Agent = { index: number; name: string; address: string; cap_unb: number; expires: number; created: number; revoked: boolean; tx: string | null };
/** A new agent key, and its setup: shown once, carries the agent's token. */
export type NewAgent = { agent: Agent; setup: string };
export type AgentSpend = { index: number; spent: number; cap: number };

/**
 * A login in the vault. The password stays in the Keychain; `vaultReveal` is the one way to read it. `code` says the
 * Keychain also holds its one-time code key, which agents fill as `vault:code:<site>:<account>`.
 */
export type VaultLogin = { site: string; account: string; kind: "derived" | "stored"; counter: number; created: number; code?: boolean };
/** What an import did. Rows it left out are counted by why, never listed. */
export type VaultImport = { added: number; codes?: number; known: number; skipped: { why: string; count: number }[] };
/** A Chromium browser on this Mac the node can drive. `downloaded`: the Chrome for Testing the node downloaded. */
export type BrowserFound = { name: string; path: string; downloaded: boolean };
/**
 * The browser the node walks and browses in: the one in `using`, which is the owner's `chosen` one when set and
 * otherwise the node's own pick (the downloaded Chrome for Testing, then Chrome, then any other Chromium browser).
 * `using` is null when the Mac has none; the node then downloads Chrome for Testing (`downloading`).
 */
export type Browsers = { using: string | null; chosen: string | null; found: BrowserFound[]; downloading: boolean; download_error: string | null };
/** What a restore from the recovery phrase did: `previous` is the key it replaced, kept in the Keychain. */
export type Restored = { address: string; previous: string | null };

/** A passkey the node keeps for a site. Its credential and key never leave the vault. */
export type Passkey = { id: string; site: string; account: string; created: number; used: number | null; how: "auto" | "manual" };
export type Passkeys = { on: boolean; never: string[]; passkeys: Passkey[] };
/** An enrolment armed: the next passkey `site` makes in that browser before `until` (ms) is kept. */
export type PasskeyArmed = { site: string; until: number; how: string };
/** The node's own updates: the version running, the newest out, and one unpacked and waiting for a quiet moment. */
export type UpdateStatus = {
  running: string;
  enabled: boolean;
  latest: string | null;
  min_version: string | null;
  /** This node is older than the network takes. */
  outdated: boolean;
  checking: boolean;
  ready: string | null;
  error: string | null;
};

/** The contracts a network runs on: the fee token (USDC), the bond token (UNB), their pool and Settlement. */
export type Deployment = { usdc: string; unb: string; pool: string; settlement: string; chain_id: number; block: number; code: string };
/** `network` is `devnet` or the live network's name. */
export type ChainStatus = { up: boolean; error: string | null; rpc: string; network: string; deployment: Deployment | null };
/**
 * The owner's wallet on the chain. Fees, deposits, earnings and the fee are USDC (`held` is the wallet's USDC); the
 * bond and `unb_held` are UNB.
 */
export type Wallet = {
  address: string;
  chain_id: number;
  block: number;
  epoch: number;
  epoch_ends_in: number;
  /** The fee token's and the bond token's addresses. */
  usdc: string;
  unb: string;
  settlement: string;
  /** USDC in the wallet: what a deposit moves, and where vested earnings are withdrawn to. */
  held: number;
  /** UNB in the wallet: what a bond posts. */
  unb_held: number;
  /** The agents' deposit in Settlement, in USDC, and a withdrawal on its way out. */
  deposit: number;
  /** The fee credit left: route fees only, spent before the deposit, never withdrawn. */
  credit: number;
  pending_withdrawal: number;
  withdraw_epoch: number;
  /** The wallet's one entry bond, in UNB: posted and withheld, its target, its base price, and any leaving. */
  bond_filled: number;
  bond_target: number;
  bond_base: number;
  bond_unbonding: number;
  bond_unbond_epoch: number;
  bond_join_epoch: number;
  /** What a new wallet would pay to join now, in UNB. */
  join_price: number;
  /** Earned all time, in USDC: as contributor, as the serving node, lines claimed, and by day. */
  earned: { entries: number; holding: number; lines: number; by_day: [number, number][] };
  /** Earnings still vesting, and vested and ready for `withdrawVested()`, in USDC. */
  vesting: number;
  vested: number;
  /** The node's one fee for every route it lists, in USDC, and how it moves. */
  fee: number;
  pricing: Pricing;
  /** How the contract splits each fee, in percent, as the node states it. */
  split: Split;
};
/** How each fee is split, in percent: the contributor, the site's escrow, the platform, the serving nodes and the burn. */
export type Split = { contributor: number; site: number; platform: number; serving: number; burn: number };
/** How the node's fee moves: by hand, or with demand once an epoch between `floor` and `ceiling` (USDC). */
export type Pricing = { auto: boolean; floor: number; ceiling: number; epoch: number; block: number; lines: number };
export type BoardRow = { contributor: string; entries: number; lines: number; earned: number; sites: number };

/** How a request the node's browser saw was sorted while learning. */
export type Sort = "page" | "data" | "asset" | "gate" | "noise";
export type Scored = { index: number; method: string; host: string; path: string; score: number; noise: boolean };
/** What the node's browser sees while a learn runs: paths, statuses and sizes, never headers or bodies. */
export type Eye =
  | { kind: "started"; walk: string; url: string; goal: string; agent: string }
  | { kind: "seen"; walk: string; n: number; method: string; host: string; path: string; status: number; bytes: number; sort: Sort }
  | { kind: "scored"; walk: string; exchanges: number; candidates: Scored[] }
  | { kind: "picked"; walk: string; index: number; method: string; host: string; path: string; by: string; reasons: string[] }
  | { kind: "saved"; walk: string; route: string; what: string; site: string; steps: number; inputs: string[] }
  | { kind: "failed"; walk: string; error: string };

/** A new picture of a walk. `settled` marks the page as the walk settled: the walk's poster. */
export type FrameNote = { walk: string; seq: number; w: number; h: number; settled: boolean };

/** A call: the light leaves the agent on start, the door answers on end. */
export type CallEvent = {
  phase: "start" | "end";
  route: string;
  site: string;
  what: string;
  agent: string;
  agent_index: number | null;
  ok: boolean | null;
  ms: number | null;
  /** What the call paid, in USDC. */
  paid_usdc: number | null;
  /** @deprecated The same amount as `paid_usdc` (USDC, despite the name); kept for older readers. */
  paid_unb: number | null;
  at: number;
};

/** A site's browser the owner can take over: the page it shows, and whether the owner has it now. */
export type HandsBrowser = { site: string; url: string; held: boolean; walk: string };
/** An agent asking for the owner on a site's page (`ask_owner`), until `expires_at`. */
export type HandsAsk = { id: string; site: string; why: string; agent: string; asked_at: number; expires_at: number };
export type Hands = { browsers: HandsBrowser[]; asks: HandsAsk[]; watching: string | null };
/** The page being watched: its address, its picture's walk (`frame(walk)`), its viewport in CSS pixels. */
export type HandsPage = { site: string; url: string; walk: string; width: number; height: number; held: boolean };
/** What the owner does on the picture. `x` and `y` are fractions of the picture from its top left. */
export type HandsInput =
  | { kind: "click"; x: number; y: number; clicks?: number }
  | { kind: "scroll"; x: number; y: number; dy: number; dx?: number }
  | { kind: "text"; text: string }
  | { kind: "key"; key: "Enter" | "Tab" | "Backspace" | "Delete" | "Escape" | "ArrowLeft" | "ArrowUp" | "ArrowRight" | "ArrowDown" | "Home" | "End" | "PageUp" | "PageDown" };

/** The node's live events, by name, with what each carries. `open` is the stream's own: it (re)connected. */
export type OwnerEvents = {
  /** Something changed: a learn, a call, a setting. Refetch what you show. */
  activity: null;
  /** The chain came up or went down: refetch `chainStatus`. */
  chain: null;
  /** The Keychain handed over the root key: refetch `identity`. */
  identity: null;
  eye: Eye;
  call: CallEvent;
  /** A new picture of a walk: fetch it with `frame(walk)`. */
  frame: FrameNote;
  /** A browser download started or ended: refetch `browsers`. */
  browser: null;
  /** A site's page changed hands: an agent asked for the owner, the owner took it or gave it back, it moved on. Refetch `hands`. */
  hands: { kind: "ask" | "held" | "given_back" | "lapsed" | "page" | "stopped"; site: string; url?: string; ask?: HandsAsk };
  /** A new picture of the watched page: fetch it with `frame(walk)`. */
  hands_frame: FrameNote;
  open: null;
};
