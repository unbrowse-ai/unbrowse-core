import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

// The window's only way to the node: Tauri commands into the Rust core. Key material never crosses; the core
// signs, the window sees addresses, amounts and results.

/** True inside the desktop app. In a plain browser there is no core, and the window says so. */
export const inApp = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export const call = <T>(cmd: string, args?: Record<string, unknown>) => invoke<T>(cmd, args);
export const on = (event: string, fn: () => void) => listen(event, fn);

export type Identity = { address: string; created: boolean };
export type NodeInfo = { name: string; version: string; api_port: number; dev: boolean };
export type Site = { host: string; walked: number | null };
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
};

export type RouteInput = { name: string; secret: boolean; default: string | null };
export type Route = {
  id: string;
  site: string;
  what: string;
  method: string;
  path: string;
  root: string;
  inputs: RouteInput[];
  steps: number;
  browser_assisted: boolean;
  write: boolean;
  provisional: boolean;
  learned_at: number;
  stats: { calls: number; passed: number; last_ms: number | null; last_at: number | null; last_error: string | null };
  listing: { entry_id: string; fee_unb: number; tx: string; listed_at: number; live: boolean } | null;
};
export type RouteChain = { id: string; listed: boolean; live: boolean; fee: number; held: boolean };

export type Candidate = { index: number; method: string; host: string; path: string; status: number; bytes: number; keys: string[]; page: boolean };
export type WalkView = { walk: string; url: string; site: string; exchanges: number; cookies: number; gates: string[]; candidates: Candidate[] };
export type CallResult = { ok: boolean; ms: number; data: unknown; error: string | null };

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

export type Agent = { index: number; name: string; address: string; cap_unb: number; expires: number; approval_usd: number; created: number; revoked: boolean; tx: string | null };
export type AgentSpend = { index: number; spent: number; cap: number };
export type Pending = { id: string; agent: string; site: string; what: string; amount_usd: number | null; threshold_usd: number; asked_at: number; expires_at: number };

export type Login = { site: string; account: string; kind: "derived" | "stored"; counter: number; created: number };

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
export type BoardRow = { contributor: string; entries: number; lines: number; earned: number; sites: number };
