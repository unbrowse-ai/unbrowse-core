// The node's own records, as the owner's commands answer them. These keep the node's snake case: a record the window
// reads is often one it sends back (settings), and it goes back as it came.

import type { Retry } from "./types.js";

export type Identity = { address: string; created: boolean };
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
  auto_buy: boolean;
  auto_buy_level: number;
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
  stats: { calls: number; passed: number; last_ms: number | null; last_at: number | null; last_error: string | null };
  listing: { entry_id: string; fee_unb: number; tx: string; listed_at: number; live: boolean } | null;
};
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
  unb: number | null;
  tx: string | null;
  note: string | null;
};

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

export type Deployment = { unb: string; settlement: string; chain_id: number; block: number };
export type ChainStatus = { up: boolean; error: string | null; rpc: string; deployment: Deployment | null };
export type Wallet = {
  address: string;
  chain_id: number;
  block: number;
  epoch: number;
  epoch_ends_in: number;
  unb: string;
  settlement: string;
  held: number;
  deposit: number;
  pending_withdrawal: number;
  withdraw_epoch: number;
  pledged: number;
  locked: number;
  free: number;
  unpledging: number;
  unpledge_epoch: number;
  p_list: number;
  p_hold: number;
  earned: { entries: number; holding: number; lines: number; by_day: [number, number][] };
};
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
