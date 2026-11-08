// What the browser window's server (vite.config.ts) lets through to the node, signed with the owner's token. Kept apart
// from the server's setup so it can be tested without starting one.
import { timingSafeEqual } from "node:crypto";
import type { IncomingMessage } from "node:http";
import { KEY_HEADER } from "./src/lib/door.ts";

/**
 * What the proxy sends on, signed: Vite's proxy takes every URL that starts with its key. The guard checks the same
 * prefix, so nothing the proxy signs (`/owner?…`, `/ownerx`) passes unchecked.
 */
export const OWNER = "/owner";

/** The names this machine answers to: a request by any other host name is a page rebound onto this port. */
const LOOPBACK = new Set(["localhost", "127.0.0.1", "[::1]"]);

/** What a page reads by GET: a walk's picture, and here the live events, which in the app come over its own line. */
const READS = new Set(["/owner/frame", "/owner/events"]);

/** Whether the request carries this server's key. */
export function hasKey(req: Pick<IncomingMessage, "headers">, key: string): boolean {
  const sent = Buffer.from(String(req.headers[KEY_HEADER] ?? ""));
  const want = Buffer.from(key);
  return sent.length === want.length && timingSafeEqual(sent, want);
}

/**
 * Whether a request to /owner comes from this window itself. The proxy signs it with the owner's token, which can do
 * anything on the node, the vault included. So the request must carry this server's key (another user or process on
 * this machine doesn't have it), the host must be this machine by name (a site rebound onto this port isn't this
 * window), and the browser's own word on where the request came from (Origin, Sec-Fetch-Site), whenever it gives one,
 * must be this page (a site open in the same browser isn't either).
 */
export function fromThisWindow(req: Pick<IncomingMessage, "headers">, key: string): boolean {
  if (!hasKey(req, key)) return false;
  const host = req.headers.host ?? "";
  if (!LOOPBACK.has(host.replace(/:\d+$/, ""))) return false;
  const origin = req.headers.origin;
  if (origin !== undefined && origin !== `http://${host}`) return false;
  const site = req.headers["sec-fetch-site"];
  if (site !== undefined && site !== "same-origin" && site !== "none") return false;
  return true;
}

/**
 * What the app's door (`window/src/door.zig` `judge`) lets a page send: the reads by GET, a query allowed (a frame
 * takes `?walk=`), and the commands in `sent` by POST, by the exact path: a POST with a query or a fragment is refused
 * there, so it is here.
 */
export function sends(method: string | undefined, url: string, sent: ReadonlySet<string>): boolean {
  if (method === "GET") return READS.has(url.split(/[?#]/)[0]);
  if (method !== "POST" || !url.startsWith(`${OWNER}/`)) return false;
  return sent.has(url.slice(OWNER.length + 1));
}
