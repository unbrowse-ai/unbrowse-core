import type { Hands, HandsAsk } from "../core";

/** What an ask is, in a line. A payment says the card and where it goes: approving it is not "done with the page". */
export function askTitle(k: HandsAsk): string {
  return k.pay ? `${k.agent} wants to pay with ${k.pay.card} on ${k.pay.merchant}` : `${k.agent} asks you to ${k.why}`;
}

/** The node can't read what a payment costs, so this says where to read it. */
export function payNote(pay: NonNullable<HandsAsk["pay"]>): string {
  return pay.route
    ? "The node can't read what this call costs: approve only if these values are what you mean to buy. This approval is for this one call."
    : `Check the amount on the page below before you approve. Approving lets the node fill this card on ${pay.merchant} for the next 10 minutes.`;
}

/** Whether `site`'s ask is a route call's payment: there is no page to watch, only the ask to answer. */
export function pageless(asks: HandsAsk[], site: string): boolean {
  return asks.some((k) => k.site === site && k.pay?.route != null);
}

/** What the frame says on every other screen: an agent waiting on the owner comes first, then a page they hold. */
export function handsNotice(h: Hands | null): { word: string; urgent: boolean } | null {
  const ask = h?.asks[0];
  if (ask) return { word: `${ask.agent} needs you on ${ask.site}`, urgent: true };
  const held = h?.browsers.find((b) => b.held);
  return held ? { word: `You have ${held.site}'s page`, urgent: false } : null;
}
