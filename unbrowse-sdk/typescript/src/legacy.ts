// What this package keeps from before, in one list: the wire names from before fees were USDC, which it still sends
// and reads for a node older than the rename, and the public names kept for code written against an earlier version.
// This file is the index; each name is handled where it is declared, and marked `@deprecated` there.
//
// Wire names (the node keeps the same pairs from its side, writing both names and reading either; each goes once no
// node that can talk to this client needs it):
//
// | Wire name  | Now          | Needed by                                     | Handled in                                |
// |------------|--------------|-----------------------------------------------|-------------------------------------------|
// | `cap_unb`  | `cap_usdc`   | a node before 13.7.0, which reads only it     | owner.ts createAgent: sent beside cap_usdc |
// | `paid_unb` | `paid_usdc`  | a node before 13.4.2, which sends only it     | paidUsdc() below                          |
//
// Public names, each going with the next major release:
//
// - types.ts: `CallResult.paidUnb` (`paidUsdc`), `CallResult.remote` (always false), `CallOptions.pays` and
//   `.paysUsd` (ignored), `Whoami.browserFetch` (`fetchesBrowser`)
// - owner.ts: `NewAgentKey.capUnb` (`capUsdc`), `.approvalUsd` (ignored); the positional forms of `createAgent`,
//   `vaultAdd`, `setPricing` and `passkeyEnrol` (one object each)
// - client.ts: `candidates()` (`verifyCandidates()`)
// - browser.ts: the positional `find(by, value, action, …)` (one `FindOptions`); `askOwner`'s `timeoutS` (`timeoutMs`)
// - errors.ts: `BrowserMissingError.fetches` (`fetchesBrowser`)
// - adapters/core.ts: `chosen` (`selectTools`)

/** What a call paid, in USDC: `paid_usdc`, else the `paid_unb` a node before 13.4.2 sends instead. */
export function paidUsdc(r: { paid_usdc?: number | null; paid_unb?: number | null }): number | null {
  if (typeof r.paid_usdc === "number") return r.paid_usdc;
  return typeof r.paid_unb === "number" ? r.paid_unb : null;
}
