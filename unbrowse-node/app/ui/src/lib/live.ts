/** Tickets for the reads of one resource: a slow answer must not write over a newer one that came first. */
export function latestOnly() {
  let last = 0;
  return {
    ask: () => ++last,
    isLatest: (ticket: number) => ticket === last,
  };
}

type Read = { data: unknown; error: string | null; loading: boolean };

/**
 * Whether the node answers. Until it first does, assumed so: the window doesn't flash a warning while it asks. After
 * that the chain's status is what shows it: it is read every few seconds and the node always answers it, so an error
 * there is the line, and node_info is read too rarely to notice.
 */
export function nodeUp(info: Read, chain: Read): boolean {
  if (info.loading) return true;
  return info.data !== null && info.error === null && chain.error === null;
}
