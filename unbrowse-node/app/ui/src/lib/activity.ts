import type { Activity } from "../core";
import { amount, usd } from "./format";

/**
 * The currency of a line's amount. The node calls the field `unb` from before fees were USDC: every amount in it is
 * USDC (fees, deposits, claims), except a stake line's (and an old bond or pledge line's), which is UNB.
 */
export const unitOf = (a: Pick<Activity, "kind">) => (["stake", "bond", "pledge"].includes(a.kind) ? "UNB" : "USDC");

/** A line's amount as the log shows it, signed: UNB as points, USDC in dollars. Nothing for a line without one. */
export function amountText(a: Pick<Activity, "kind" | "unb">): string | null {
  if (a.unb == null) return null;
  if (unitOf(a) === "UNB") return `${amount(a.unb, { sign: true })} UNB points`;
  return `${a.unb < 0 ? "-" : "+"}${usd(Math.abs(a.unb))}`;
}

export const resultStatus = (r: string) => (r === "failed" || r === "declined" ? "fail" : r === "passed" || r === "done" ? "ok" : "idle");

/** A line's result as a word, capitalised; an empty result stays empty. */
export const resultWord = (r: string) => r.charAt(0).toUpperCase() + r.slice(1);

/** The log as CSV, every field quoted: a note can hold commas, quotes and line breaks. */
export function toCsv(rows: Activity[]) {
  const q = (v: unknown) => `"${String(v ?? "").replaceAll('"', '""')}"`;
  const head = ["time", "who", "site", "what", "kind", "result", "ms", "amount", "currency", "reference", "note"];
  const body = rows.map((r) => [new Date(r.at * 1000).toISOString(), r.who, r.site, r.what, r.kind, r.result, r.ms ?? "", r.unb ?? "", r.unb == null ? "" : unitOf(r), r.tx ?? "", r.note ?? ""].map(q).join(","));
  return [head.join(","), ...body].join("\n");
}
