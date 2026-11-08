// Figures as the screens show them. On the main path money is dollars ($): USDC is one dollar each, and works underneath.
// Stake is UNB points, never given a dollar value made up (PRD FR-5b asks for the pool's time-weighted
// price). Under Advanced, amounts may be shown in their own currency, named beside them.

/** The node's fee until it sets one: what every route it lists is priced at to start. */
export const START_FEE = 0.01;

const fixed = (n: number, d: number) => n.toLocaleString("en-US", { minimumFractionDigits: d, maximumFractionDigits: d });

/** An amount, without its currency: the label beside it says which. */
export function amount(n: number, { sign = false, decimals = 2 } = {}) {
  const s = fixed(Math.abs(n), decimals);
  return `${sign ? (n < 0 ? "-" : "+") : n < 0 ? "-" : ""}${s}`;
}

export function usd(n: number) {
  return `${n < 0 ? "-" : ""}$${fixed(Math.abs(n), 2)}`;
}

/** A decimal string of USDC from the node (balances, spend, earnings), as dollars; none reads as $0.00. */
export const dollars = (s: string | null | undefined) => usd(Number(s ?? 0));

/** A per-call price, which is often under a cent: dollars to three places, more where it has them (USDC has six). */
export function usd3(n: number) {
  const d = Math.abs(n) > 0 && Math.abs(n) < 0.001 ? 6 : 3;
  return `${n < 0 ? "-" : ""}$${Math.abs(n).toLocaleString("en-US", { minimumFractionDigits: d, maximumFractionDigits: d })}`;
}

export function pct(n: number, d = 1) {
  return `${fixed(n * 100, d)}%`;
}

export function count(n: number) {
  return n.toLocaleString("en-US");
}

/** "3 min ago", "2 days ago" from seconds since the epoch. */
export function ago(secs: number | null | undefined, now = Date.now()) {
  if (secs == null) return "Never";
  const s = Math.max(0, Math.round(now / 1000 - secs));
  if (s < 60) return "Just now";
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min ago`;
  const h = Math.round(m / 60);
  if (h < 24) return `${h} h ago`;
  const d = Math.round(h / 24);
  return d === 1 ? "Yesterday" : `${d} days ago`;
}

export function date(secs: number) {
  return new Date(secs * 1000).toLocaleDateString("en-GB", { day: "numeric", month: "short", year: "numeric" });
}

export function clock(secs: number) {
  return new Date(secs * 1000).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
}

export function duration(secs: number) {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  return h ? `${h} h ${m} min` : `${m} min`;
}

/** An address or a hash, cut to its first six and last four characters; one that short already stays whole. */
export function shortHex(addr: string) {
  return addr.length > 12 ? `${addr.slice(0, 6)}…${addr.slice(-4)}` : addr;
}

/** What a cash-out did. The node answers an empty transaction when nothing was earned yet: nothing was sent. */
export function cashedOut(tx: string): string {
  return tx ? "Sent." : "Nothing was ready to cash out yet.";
}
