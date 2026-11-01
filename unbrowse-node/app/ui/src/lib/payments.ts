import type { ChainStatus } from "../core";

/**
 * Whether the node can take and make payments, read from the chain's status. The devnet is test mode: its money is
 * minted on this machine. A live network pays for real once it has a Settlement to use; until then payments aren't
 * open there, and nothing that needs them is offered (no faucet, no "local chain").
 */
export type Payments = "test" | "open" | "not_open" | "offline" | "starting";

export function payments(c: ChainStatus | null | undefined): Payments {
  if (!c) return "starting";
  if (c.network === "devnet") return c.up ? "test" : c.error ? "offline" : "starting";
  if (c.up) return "open";
  if (c.settlement_missing) return "not_open";
  return c.error ? "offline" : "starting";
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
  return (c?.network ?? "devnet") === "devnet";
}
