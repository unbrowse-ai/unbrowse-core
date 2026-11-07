/**
 * Whether a route may go from this node. A listed one must be delisted first, or other nodes keep fetching a body that
 * is gone. What the chain says is a copy, and missing while the chain loads or fails, so the route's own record counts
 * too, and with no copy at all a route that was ever listed waits.
 */
export function mayDelete(listing: { live: boolean } | null | undefined, chainLive: boolean, chainRead: boolean): boolean {
  if (chainLive) return false;
  if (!listing) return true;
  return !listing.live && chainRead;
}
