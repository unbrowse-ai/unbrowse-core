import { ASSUMED_USD_PER_UNB } from "../sample";

const fixed = (n: number, d: number) => n.toLocaleString("en-US", { minimumFractionDigits: d, maximumFractionDigits: d });

/** A UNB amount: two decimals, thousands separators, the sign only when asked. */
export function unb(n: number, { sign = false, decimals = 2 } = {}) {
  const s = fixed(Math.abs(n), decimals);
  return `${sign ? (n < 0 ? "-" : "+") : n < 0 ? "-" : ""}${s}`;
}

/** The dollar estimate beside a UNB amount, at the pool's assumed time-weighted price. Never shown alone. */
export function usdEst(n: number) {
  const usd = Math.abs(n) * ASSUMED_USD_PER_UNB;
  if (usd === 0) return "about $0";
  if (usd < 0.01) return "under $0.01";
  return `about $${fixed(usd, 2)}`;
}

export function usd(n: number) {
  return `$${fixed(n, 2)}`;
}

export function pct(n: number, d = 1) {
  return `${fixed(n * 100, d)}%`;
}

export function count(n: number) {
  return n.toLocaleString("en-US");
}

/** "3 min ago", "2 days ago" from seconds since the epoch. */
export function ago(secs: number | null, now = Date.now()) {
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
