// Figures as the screens show them. An amount is shown in its own currency, named beside it: fees, deposits, caps and
// earnings are USDC, the bond is UNB. No dollar estimate of UNB is shown rather than one made up (PRD FR-5b asks for
// the pool's time-weighted price).

const fixed = (n: number, d: number) => n.toLocaleString("en-US", { minimumFractionDigits: d, maximumFractionDigits: d });

/** An amount, without its currency: the label beside it says which. */
export function amount(n: number, { sign = false, decimals = 2 } = {}) {
  const s = fixed(Math.abs(n), decimals);
  return `${sign ? (n < 0 ? "-" : "+") : n < 0 ? "-" : ""}${s}`;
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

export function short(addr: string) {
  return addr.length > 12 ? `${addr.slice(0, 6)}…${addr.slice(-4)}` : addr;
}
