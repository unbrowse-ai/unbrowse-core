// Sample figures for everything that lives on the chain: entries, earnings, the wallet, keys, activity and the
// leaderboard. The Settlement contract is not deployed yet, so none of this is real; every block that reads from
// here says "Sample" in its header. The sites are the ones this node's browser has really walked. What the node
// really holds (its identity, the sites it walked, its live sessions) comes from core.ts instead.
//
// Amounts are test UNB, as in the closed pilot. Dollar figures are estimates at an assumed pool price, because no
// UNB price exists yet (PRD §4, US-008): they are labelled as estimates wherever they show.
import type { StatusValue } from "@/components/quartz/ui/status";

/** The pool's time-weighted price the estimates assume, in dollars per UNB. */
export const ASSUMED_USD_PER_UNB = 0.001;
/** Split of a detail fee (FR-6). */
export const SPLIT = { contributor: 0.6, website: 0.3, holders: 0.1 } as const;
/** Listing and holding pledges, dollar-anchored (FR-39, FR-40), in UNB at the assumed price. */
export const P_LIST = 1 / ASSUMED_USD_PER_UNB;
export const P_HOLD = 0.1 / ASSUMED_USD_PER_UNB;
/** Key-share holders that answer a fetch (3 of 5, FR-13c). */
export const HOLDERS_SERVING = 3;

export const NOW = new Date("2026-10-21T16:50:00+08:00");

// ---- My routes (Figure 2) -------------------------------------------------------------------------------------

export type EntryState = "best" | "competing" | "losing" | "broken";
export type PricingMode = "manual" | "dollar" | "beat";

export type Entry = {
  id: string;
  site: string;
  what: string;
  method: "GET" | "POST";
  path: string;
  rank: number;
  of: number;
  /** Share of paid uses whose receipts passed, last 7 epochs. */
  pass7d: number;
  /** Paid detail fetches that passed, last 24 hours. */
  fetches24h: number;
  /** Fetches whose call failed in the last 24 hours: never charged. */
  failed24h: number;
  fee: number;
  market: [number, number];
  mode: PricingMode;
  state: EntryState;
  /** Weighted rating from receipts, out of 5. */
  rating: number;
  protected?: boolean;
  write?: boolean;
  /** For a broken entry: what happened, in words. */
  note?: string;
};

export const entries: Entry[] = [
  { id: "r-bk-search", site: "www.booking.com", what: "Search stays by city and dates", method: "POST", path: "/dml/graphql", rank: 1, of: 3, pass7d: 0.989, fetches24h: 412, failed24h: 4, fee: 0.1, market: [0.09, 0.14], mode: "manual", state: "best", rating: 4.8 },
  { id: "r-cs-search", site: "www.carousell.sg", what: "Search listings", method: "POST", path: "/ds/filter/cf/4.0/search/", rank: 1, of: 1, pass7d: 0.992, fetches24h: 286, failed24h: 2, fee: 0.08, market: [0.08, 0.08], mode: "manual", state: "best", rating: 4.9, protected: true },
  { id: "r-lz-catalog", site: "www.lazada.sg", what: "Product search", method: "GET", path: "/catalog/", rank: 2, of: 3, pass7d: 0.935, fetches24h: 121, failed24h: 8, fee: 0.09, market: [0.07, 0.11], mode: "beat", state: "competing", rating: 4.3 },
  { id: "r-so-search", site: "stackoverflow.com", what: "Search questions", method: "GET", path: "/search", rank: 1, of: 2, pass7d: 0.981, fetches24h: 73, failed24h: 1, fee: 0.06, market: [0.05, 0.06], mode: "manual", state: "best", rating: 4.7 },
  { id: "r-ss-seats", site: "ticketing.sistic.com.sg", what: "Show dates and seats left", method: "GET", path: "/sistic/api/performance/seatmap", rank: 1, of: 2, pass7d: 0.96, fetches24h: 64, failed24h: 3, fee: 0.2, market: [0.18, 0.25], mode: "dollar", state: "best", rating: 4.6, protected: true },
  { id: "r-uq-stock", site: "www.uniqlo.com", what: "Stock by store", method: "GET", path: "/sg/api/commerce/v5/en/products/{id}/stock", rank: 1, of: 2, pass7d: 0.978, fetches24h: 57, failed24h: 1, fee: 0.1, market: [0.1, 0.12], mode: "manual", state: "best", rating: 4.7 },
  { id: "r-sk-fps3", site: "www.skyscanner.net", what: "Flight prices", method: "GET", path: "/g/conductor/v1/fps3/search", rank: 3, of: 4, pass7d: 0.714, fetches24h: 27, failed24h: 11, fee: 0.12, market: [0.08, 0.15], mode: "beat", state: "broken", rating: 3.1, protected: true, note: "The site changed its sensor script at 09:12. Callers fell back to the next-best entry; your node relearns it the next time an agent of yours searches flights." },
  { id: "r-rd-search", site: "www.reddit.com", what: "Search posts", method: "GET", path: "/svc/shreddit/search", rank: 3, of: 5, pass7d: 0.88, fetches24h: 22, failed24h: 3, fee: 0.05, market: [0.03, 0.06], mode: "beat", state: "losing", rating: 3.9 },
  { id: "r-hn-front", site: "news.ycombinator.com", what: "Front page", method: "GET", path: "/news", rank: 2, of: 6, pass7d: 0.995, fetches24h: 9, failed24h: 0, fee: 0.02, market: [0.01, 0.03], mode: "manual", state: "competing", rating: 4.5 },
];

export const stateWord: Record<EntryState, { word: string; status: StatusValue }> = {
  best: { word: "Best", status: "ok" },
  competing: { word: "Competing", status: "idle" },
  losing: { word: "Losing ground", status: "warn" },
  broken: { word: "Broken", status: "fail" },
};

export const modeWord: Record<PricingMode, string> = { manual: "Manual", dollar: "Dollar target", beat: "Beat competitors" };

/** What an entry earned today: the contributor's 60% of every passed fetch. */
export const entryEarned = (e: Entry) => e.fetches24h * e.fee * SPLIT.contributor;

// ---- Routes this node holds for the network (US-018) ------------------------------------------------------------

export type Held = { site: string; what: string; served24h: number; fee: number; rating: number; underwater?: boolean };

export const held: Held[] = [
  { site: "www.booking.com", what: "Room availability by hotel", served24h: 188, fee: 0.11, rating: 4.9 },
  { site: "www.bbc.com", what: "Article by URL", served24h: 142, fee: 0.03, rating: 4.8 },
  { site: "en.wikipedia.org", what: "Page summary", served24h: 96, fee: 0.01, rating: 4.9, underwater: true },
  { site: "github.com", what: "Find issues", served24h: 61, fee: 0.04, rating: 4.7 },
  { site: "www.lazada.sg", what: "Product reviews", served24h: 33, fee: 0.07, rating: 4.6 },
  { site: "queue.sistic.com.sg", what: "Queue position", served24h: 12, fee: 0.05, rating: 4.4 },
];

/** A holder's part of the holders' 10%: the three that answer share it. */
export const heldEarned = (h: Held) => (h.served24h * h.fee * SPLIT.holders) / HOLDERS_SERVING;

// ---- Earnings ---------------------------------------------------------------------------------------------------

export const earnedToday = {
  entries: entries.reduce((s, e) => s + entryEarned(e), 0),
  skills: 0,
  holding: held.reduce((s, h) => s + heldEarned(h), 0),
};
export const earnedTodayTotal = earnedToday.entries + earnedToday.skills + earnedToday.holding;

/** UNB earned per epoch since the node's first entry went live on 10 October; the last day is today so far. */
const pastDays = [0, 0, 1.92, 6.4, 11.85, 15.2, 21.67, 26.03, 33.9, 38.42, 41.06, 52.77, 58.1];
export const daily = [...pastDays, Math.round(earnedTodayTotal * 100) / 100].map((earned, i) => {
  const d = new Date(Date.UTC(2026, 9, 8 + i));
  return { day: d.toLocaleDateString("en-GB", { day: "numeric", month: "short", timeZone: "UTC" }), earned };
});

// ---- Wallet (Figure 3) ------------------------------------------------------------------------------------------

export const wallet = {
  /** UNB deposit in the Settlement contract that agents pay from. */
  deposit: 18420,
  /** Auto-buy tops the deposit up to this level from the dollar balance. */
  autoBuyLevel: 10000,
  autoBuy: true,
  /** Claimed UNB held in the wallet, not yet moved into the deposit. */
  held: 1284.5,
  pendingWithdrawal: null as null | { amount: number; available: string },
  /** The owner's own pledged UNB, besides the starter pledge. */
  pledgedOwn: 2000,
  starter: { amount: 10 / ASSUMED_USD_PER_UNB, lent: "2026-10-09", recallAfterIdleEpochs: 14, idleEpochs: 0 },
  trial: { granted: 0.1 / ASSUMED_USD_PER_UNB, left: 37.2 },
  failure: { paid30: 905, failed30: 19, paidAll: 1128, failedAll: 23 },
  recovery: { backupKeySaved: "2026-10-08", passkeySynced: true },
  agentId: 4182,
  wallet: "0x7a1c2b9e4f0d3a8c6b5e1d2f9a0c4b7e3d8fe93f",
};

export const pledges = {
  listing: entries.length * P_LIST,
  holding: held.length * P_HOLD,
  get capacity() {
    return wallet.pledgedOwn + wallet.starter.amount;
  },
  get free() {
    return this.capacity - this.listing - this.holding;
  },
};

export type AgentKey = { name: string; address: string; capUnb: number; spentUnb: number; approvalUsd: number; expires: string; where: string };

export const agentKeys: AgentKey[] = [
  { name: "Claude Code", where: "This Mac", address: "0x3f9e0c7b21a64d58e9f1c2b0a7d4e6f8c1b3a5d9", capUnb: 5000, spentUnb: 1238.4, approvalUsd: 25, expires: "2026-11-12" },
  { name: "Research agent", where: "Cloud", address: "0x19be4a7c2d8f0e3b6a1c9d5f2e8b0a4c7d3e02aa", capUnb: 2000, spentUnb: 311.06, approvalUsd: 0, expires: "2026-10-30" },
  { name: "Shopping assistant", where: "Cloud", address: "0xc04d8e2a6b1f9c3d7e0a5b2c8f4d1e6a9b3c71b0", capUnb: 1000, spentUnb: 148.2, approvalUsd: 25, expires: "2026-11-01" },
];

// ---- Activity (Figure 6) ----------------------------------------------------------------------------------------

export type ActivityKind = "detail" | "execute" | "skill" | "purchase" | "write" | "claim" | "pledge";
export type Activity = {
  time: string;
  agent: string;
  site: string;
  what: string;
  kind: ActivityKind;
  /** UNB out of the deposit (negative) or into the wallet (positive); null when nothing moved. */
  unb: number | null;
  result: "passed" | "failed" | "not charged" | "done" | "sponsored";
  rating?: number;
  note?: string;
};

export const kindWord: Record<ActivityKind, string> = {
  detail: "Detail fetch",
  execute: "Execute",
  skill: "Skill call",
  purchase: "Auto-buy",
  write: "On-chain write",
  claim: "Claim",
  pledge: "Pledge",
};

export const activity: Activity[] = [
  { time: "16:48", agent: "Shopping assistant", site: "ticketing.sistic.com.sg", what: "Book 2 seats, Les Misérables, 14 Nov", kind: "execute", unb: null, result: "not charged", note: "Waiting for your approval: $148.00 is over the key's $25 threshold" },
  { time: "16:47", agent: "Shopping assistant", site: "ticketing.sistic.com.sg", what: "Show dates and seats left", kind: "detail", unb: -0.2, result: "passed", rating: 5 },
  { time: "16:31", agent: "Claude Code", site: "www.skyscanner.net", what: "Flight prices, SIN to NRT", kind: "detail", unb: null, result: "not charged", note: "Entry by deck-node failed; fell back to the entry by 0x91f2…, which passed" },
  { time: "16:31", agent: "Claude Code", site: "www.skyscanner.net", what: "Flight prices, SIN to NRT", kind: "detail", unb: -0.09, result: "passed", rating: 4 },
  { time: "16:02", agent: "Network", site: "Settlement", what: "Claimed 214 receipt lines", kind: "claim", unb: 41.36, result: "done" },
  { time: "16:02", agent: "Network", site: "Relayer 0x5c1d…", what: "Write fee for the claim", kind: "write", unb: -0.42, result: "done" },
  { time: "15:40", agent: "Research agent", site: "stackoverflow.com", what: "Search questions: tokio select timeout", kind: "detail", unb: -0.06, result: "passed", rating: 5 },
  { time: "15:39", agent: "Research agent", site: "news.ycombinator.com", what: "Front page", kind: "detail", unb: -0.02, result: "passed", rating: 5 },
  { time: "15:12", agent: "Claude Code", site: "github.com", what: "Find issues: label bug", kind: "detail", unb: -0.04, result: "failed", note: "Returned an empty page; not charged, rated 1" },
  { time: "14:55", agent: "Node", site: "Pool UNB/USDC", what: "Topped the deposit up to 10,000 UNB", kind: "purchase", unb: 6200, result: "done", note: "$6.23 spent, pool fee $0.03" },
  { time: "14:21", agent: "Node", site: "www.uniqlo.com", what: "Published Stock by store", kind: "pledge", unb: -1000, result: "done", note: "Listing pledge locked" },
  { time: "14:21", agent: "Node", site: "Relayer 0x5c1d…", what: "Commit and reveal for Stock by store", kind: "write", unb: -0.38, result: "done" },
  { time: "11:08", agent: "Claude Code", site: "www.carousell.sg", what: "Search listings: herman miller", kind: "detail", unb: -0.08, result: "passed", rating: 5 },
  { time: "09:30", agent: "Research agent", site: "www.reddit.com", what: "Search posts: arc testnet", kind: "detail", unb: null, result: "passed", note: "Trial credit: pays only the holders" },
];

// ---- Vault (Figure 4) and agent access (Figure 5) ---------------------------------------------------------------

export type LoginKind = "passkey" | "derived" | "stored";
export const loginWord: Record<LoginKind, string> = { passkey: "Website passkey", derived: "Derived password", stored: "Stored password" };

export const logins: { site: string; account: string; kind: LoginKind; upgrade?: boolean }[] = [
  { site: "github.com", account: "lewis", kind: "passkey" },
  { site: "www.booking.com", account: "lewis@…", kind: "derived" },
  { site: "www.carousell.sg", account: "lewistham", kind: "stored", upgrade: true },
  { site: "ticketing.sistic.com.sg", account: "lewis@…", kind: "stored" },
  { site: "www.linkedin.com", account: "lewis@…", kind: "derived" },
  { site: "www.lazada.sg", account: "+65 •••• 4471", kind: "passkey" },
];

export const backup = { where: "iCloud Drive", version: 37, at: "2026-10-21 14:21", hash: "0x8d41e07c5a2b9f13c6d0e84a7b2f915c3e6d0a48b17f2c9e5d3a0b6c8e1f4a72", onArc: true };

export type Grant = { agent: string; site: string; may: string; capUsd: number | null; expires: string };

export const grants: Grant[] = [
  { agent: "Shopping assistant", site: "ticketing.sistic.com.sg", may: "Search, hold and book seats", capUsd: 200, expires: "2026-11-01" },
  { agent: "Shopping assistant", site: "www.carousell.sg", may: "Search and message sellers", capUsd: null, expires: "2026-11-01" },
  { agent: "Claude Code", site: "github.com", may: "Read issues and open pull requests", capUsd: null, expires: "2026-11-12" },
  { agent: "Research agent", site: "www.linkedin.com", may: "Read profiles and send messages", capUsd: null, expires: "2026-10-30" },
];

export const approval = {
  agent: "Shopping assistant",
  site: "ticketing.sistic.com.sg",
  action: "Book 2 seats, Les Misérables, Sat 14 Nov 20:00, Stalls row F",
  amountUsd: 148,
  thresholdUsd: 25,
  capUsd: 200,
  readBack: "The booking reference appears under My bookings on ticketing.sistic.com.sg",
  expiresInSec: 262,
};

// ---- Leaderboard (US-023) ---------------------------------------------------------------------------------------

export type Board = { who: string; you?: boolean; routes: number; picked: number; pass: number; sites: number; month: number; all: number };

export const board: Board[] = [
  { who: "0x91f2…a7c0", routes: 64, picked: 41, pass: 0.982, sites: 22, month: 2841.6, all: 3310.2 },
  { who: "mapmaker.unb", routes: 38, picked: 29, pass: 0.976, sites: 17, month: 1904.15, all: 2288.4 },
  { who: "0x2b07…19de", routes: 27, picked: 18, pass: 0.991, sites: 9, month: 1120.4, all: 1120.4 },
  { who: "deck-node", you: true, routes: 9, picked: 8, pass: 0.957, sites: 9, month: 361.37, all: 361.37 },
  { who: "0xe4c9…0b52", routes: 12, picked: 6, pass: 0.944, sites: 6, month: 288.9, all: 301.5 },
  { who: "sg-routes.unb", routes: 7, picked: 5, pass: 0.97, sites: 5, month: 140.2, all: 140.2 },
  { who: "0x7d33…ee81", routes: 4, picked: 2, pass: 0.9, sites: 2, month: 22.8, all: 22.8 },
];

export const network = { operatorsListing: 23, operatorsHolding: 17, largestListShare: 0.31, largestHoldShare: 0.24, epoch: 14 };

// The figures that appear twice must agree. Read the console in dev.
console.assert(entries.filter((e) => e.state === "best").length === 5, "five entries are best");
console.assert(Math.abs(daily.at(-1)!.earned - earnedTodayTotal) < 0.01, "today's bar is today's total");
console.assert(pledges.free >= 0, "pledges fit the capacity");
console.assert(board.find((b) => b.you)!.month === board.find((b) => b.you)!.all, "a two-week-old node's month is its all-time");
