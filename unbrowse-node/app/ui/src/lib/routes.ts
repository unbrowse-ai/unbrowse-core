import type { Route, ShareBlocked, ShareRoute } from "../core";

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

// A listed route stays listed whatever is said of it here (R2.16): the only way off is its signed delist, under Listing,
// so no button here promises one.
export const canShare = (r: ShareRoute) => r.why !== "not_shareable" && r.why !== "excluded" && r.why !== "local" && r.why !== "listed";
export const isShared = (r: ShareRoute) => r.share !== false && !["off", "opted_out", "not_shareable", "excluded"].includes(r.why);

/** Why sharing is held up, as the owner can act on it. */
const BLOCKED: Record<ShareBlocked["kind"], string> = {
  no_gas: "Add funds on Money",
  network_off: "Off the peer network",
  locked: "Key not unlocked",
  no_settlement: "Payments not open",
};

/** Where a route stands for sharing: its status, its word, and a note only when the owner can act on it. */
export function shareWords(r: ShareRoute): ["ok" | "idle" | "warn" | "running" | "waiting", string, string | null] {
  switch (r.why) {
    case "listed":
      return ["ok", "Shared", null];
    case "unspread":
      return ["waiting", "Waiting to spread", r.poster ? "Waiting for the reserve's next root" : "Needs a few cents for network fees to post its root"];
    case "local":
      return ["idle", "On this Mac", null];
    case "preview":
      return ["waiting", "Will be shared", null];
    case "queued":
      return ["running", "Listing next", null];
    case "below_threshold":
    case "not_run_yet":
      return ["idle", "Not shared yet", null];
    case "cap_reached":
      return ["waiting", "Shared tomorrow", null];
    case "blocked":
      return ["warn", "Waiting", BLOCKED[r.reason.kind]];
    case "failed":
      return ["warn", "Waiting", r.error];
    case "off":
      return ["idle", "Sharing off", null];
    case "opted_out":
      return ["idle", "Kept off", null];
    case "excluded":
      return ["idle", "Excluded", null];
    case "not_shareable":
      return ["idle", "Can't be shared", r.reason];
  }
}

/** A site's name as both views of it say it: its host without a leading www. */
export const bareHost = (host: string) => host.replace(/^www\./, "");

/** The site a route was learned on: its root's host, or the site it names when the root doesn't read as a URL. */
export function rootHost(r: Pick<Route, "root" | "site">): string {
  try {
    return bareHost(new URL(r.root).host);
  } catch {
    return bareHost(r.site);
  }
}

/** Whether a route belongs to a site, by the whole host: x.com's routes are not box.com's. */
export const onSite = (r: Pick<Route, "root" | "site">, host: string) => rootHost(r) === bareHost(host) || bareHost(r.site) === bareHost(host);
