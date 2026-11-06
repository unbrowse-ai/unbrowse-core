// What the first-run screen decides, on plain values. The node holds the version (`terms::TERMS_VERSION`) and the rule
// (`terms::standing`); these only read what it answers.

/** Whether the owner has yet to answer for the terms this node carries. A node older than the question names none. */
export function termsDue(accepted: string | null | undefined, current: string | undefined): boolean {
  return !!current && accepted !== current;
}

/** The choice to show: the owner's, else what they chose before, read from settings once they have arrived. */
export function keepsOff(choice: boolean | null, peerNetwork: boolean | undefined): boolean {
  return choice ?? peerNetwork === false;
}

/** Whether opening the node has an answer to record: the terms are due, or the owner made a choice here. Only looking
 *  at the screen, or leaving it without touching it, records nothing. */
export function hasAnswer(due: boolean, choice: boolean | null): boolean {
  return due || choice !== null;
}
