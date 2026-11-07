// What a withdrawal from the deposit can do, as LeanSettlement's `requestWithdraw` and `withdraw` rule it.

type Account = { epoch: number; deposit: number; pending_withdrawal: number; withdraw_epoch: number };

/** Whether a withdrawal asked for can be completed now. */
export function withdrawReady(w: Account): boolean {
  return w.pending_withdrawal > 0 && w.epoch >= w.withdraw_epoch;
}

/** The most a new request can ask for: the contract takes only what isn't already leaving. */
export function askable(w: Account): number {
  return Math.max(0, w.deposit - w.pending_withdrawal);
}

/** What completing pays: claims made meanwhile can draw the deposit below what was asked for, and only what is left goes. */
export function leaving(w: Account): number {
  return Math.min(w.pending_withdrawal, w.deposit);
}

/** A new request moves the date of everything already leaving, so the dialog says so first. */
export function askAgainNote(w: Account, amount: (n: number) => string): string | null {
  if (w.pending_withdrawal <= 0) return null;
  return withdrawReady(w)
    ? `${amount(leaving(w))} USDC is ready to complete now. Asking again starts the two days over for all of it: complete it first.`
    : `${amount(leaving(w))} USDC is already leaving. Asking again adds to it and starts the two days over for all of it.`;
}
