import type { ChainStatus, Money } from "../core";

/** Whether the node can take and make payments, as it says itself (`money::payments`). */
export type Payments = Money["payments"];

/** The word for each, as every screen says it: the header badge, the node's checks, Money. */
export const PAYMENTS_WORD: Record<Payments, string> = {
  test: "Test mode",
  open: "Payments on",
  not_open: "Payments not open yet",
  offline: "Payments offline",
  starting: "Starting",
};

const isPayments = (p: string): p is Payments => Object.hasOwn(PAYMENTS_WORD, p);

/** The chain answer's `payments`, a plain string there, read as one of the node's words; "starting" until it answers. */
export function payments(c: ChainStatus | null | undefined): Payments {
  const p = c?.payments;
  return p !== undefined && isPayments(p) ? p : "starting";
}

/** Whether the test faucet and the local chain belong on screen: on the devnet only. */
export function isDevnet(c: ChainStatus | null | undefined): boolean {
  return c?.network === "devnet";
}
