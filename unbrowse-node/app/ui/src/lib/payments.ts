import type { ChainStatus } from "../core";

/** Whether the node can take and make payments, as it says itself (`money::payments`). */
export type Payments = "test" | "open" | "not_open" | "offline" | "starting";

export function payments(c: ChainStatus | null | undefined): Payments {
  return (c?.payments as Payments | undefined) ?? "starting";
}

/** The word for each, as the header badge and the Money screen say it. */
export const PAYMENTS_WORD: Record<Payments, string> = {
  test: "Test mode",
  open: "Payments on",
  not_open: "Payments aren't open on this network yet",
  offline: "Payments offline",
  starting: "Starting",
};

/** Whether the test faucet and the local chain belong on screen: on the devnet only. */
export function isDevnet(c: ChainStatus | null | undefined): boolean {
  return c?.network === "devnet";
}
