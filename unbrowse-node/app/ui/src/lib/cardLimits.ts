// What the owner typed for a card limit, as the node's `card_limit` takes it (spec §103). The node checks the same rules
// and says why it refuses; these say it before anything is sent, in the window's words.

export type LimitForm = { card: string; site: string; perPayment: string; perDay: string };
export type LimitArgs = { card: string; site: string; per_payment: number; per_day: number };

/** An amount as typed: digits with at most one decimal point, a thousands comma allowed. */
function amountOf(text: string): number | null {
  const plain = text.trim().replace(/,/g, "");
  if (!/^\d+(\.\d+)?$/.test(plain)) return null;
  return Number(plain);
}

/**
 * The arguments for `card_limit`, or why there are none. A day's limit left empty is one payment's: the node's command
 * line does the same.
 */
export function limitArgs(f: LimitForm): { args: LimitArgs } | { error: string } {
  const card = f.card.trim();
  const site = f.site.trim();
  if (!card) return { error: "Say which card: its label in the vault." };
  if (!site) return { error: "Say which site the limit is for." };
  const perPayment = amountOf(f.perPayment);
  if (perPayment === null || perPayment <= 0) return { error: "A payment's limit is an amount above zero." };
  const perDay = f.perDay.trim() === "" ? perPayment : amountOf(f.perDay);
  if (perDay === null) return { error: "A day's limit is an amount." };
  if (perDay < perPayment) return { error: "A day's limit can't be under the limit on one payment." };
  return { args: { card, site, per_payment: perPayment, per_day: perDay } };
}

/** Taking a limit away: a payment's limit of zero. Every payment with that card on that site asks again. */
export function removeArgs(l: { card: string; site: string }): LimitArgs {
  return { card: l.card, site: l.site, per_payment: 0, per_day: 0 };
}

/** What has gone out today against a day's limit, counting only today's spending. */
export function spentToday(l: { day: number; spent: number }, now = Date.now()): number {
  return l.day === Math.floor(now / 1000 / 86400) ? l.spent : 0;
}
