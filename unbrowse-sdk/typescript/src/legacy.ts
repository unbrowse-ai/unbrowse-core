// The wire names from before fees were USDC, in one place: what this client still sends and reads for a node older
// than the rename, and when each can go. The node keeps the same pairs from its side (it writes both names, and reads
// either), so each goes once no node that can talk to this client needs it.
//
// | Wire name  | Now          | Needed by                                     | Here                              |
// |------------|--------------|-----------------------------------------------|-----------------------------------|
// | `cap_unb`  | `cap_usdc`   | a node before 13.7.0, which reads only it     | sent beside `cap_usdc`            |
// | `paid_unb` | `paid_usdc`  | a node before 13.4.2, which sends only it     | read when `paid_usdc` is absent   |
//
// The public names kept with them (`capUnb`, `paidUnb`, `approvalUsd`, `pays`, `paysUsd`) are `@deprecated` where
// they are declared, and go with a major release.

/** What a call paid, in USDC: `paid_usdc`, else the `paid_unb` a node before 13.4.2 sends instead. */
export function paidUsdc(r: { paid_usdc?: number | null; paid_unb?: number | null }): number | null {
  if (typeof r.paid_usdc === "number") return r.paid_usdc;
  return typeof r.paid_unb === "number" ? r.paid_unb : null;
}
