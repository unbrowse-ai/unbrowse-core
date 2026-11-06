import { randomBytes, timingSafeEqual } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import type { IncomingMessage, ServerResponse } from "node:http";
import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin } from "vite";
import { nodeAddress, ownerToken } from "../../../unbrowse-sdk/typescript/src/local.ts";

const SDK = path.resolve(import.meta.dirname, "../../../unbrowse-sdk/typescript/src");

/**
 * This server's key, made fresh each start and printed only in the link it shows its owner. The page sends it back on
 * every /owner request: a port on this machine is open to every user and process on it, a printed link is not.
 */
const KEY = randomBytes(24).toString("hex");
export const KEY_HEADER = "x-unbrowse-window";

function hasKey(req: IncomingMessage): boolean {
  const sent = Buffer.from(String(req.headers[KEY_HEADER] ?? ""));
  const key = Buffer.from(KEY);
  return sent.length === key.length && timingSafeEqual(sent, key);
}

/** The names this machine answers to: a request by any other host name is a page rebound onto this port. */
const LOOPBACK = new Set(["localhost", "127.0.0.1", "[::1]"]);

/**
 * Whether a request to /owner comes from this window itself. The proxy below signs it with the owner's token, which
 * can do anything on the node, the vault included. So the request must carry this server's key (another user or
 * process on this machine doesn't have it), the host must be this machine by name (a site rebound onto this port isn't
 * this window), and the browser's own word on where the request came from (Origin, Sec-Fetch-Site), whenever it gives
 * one, must be this page (a site open in the same browser isn't either).
 */
export function fromThisWindow(req: IncomingMessage): boolean {
  if (!hasKey(req)) return false;
  const host = req.headers.host ?? "";
  if (!LOOPBACK.has(host.replace(/:\d+$/, ""))) return false;
  const origin = req.headers.origin;
  if (origin !== undefined && origin !== `http://${host}`) return false;
  const site = req.headers["sec-fetch-site"];
  if (site !== undefined && site !== "same-origin" && site !== "none") return false;
  return true;
}

/**
 * What the proxy below sends on, signed: Vite's proxy takes every URL that starts with its key. The guard checks the
 * same prefix, so nothing the proxy signs (`/owner?…`, `/ownerx`) passes unchecked.
 */
const OWNER = "/owner";

/**
 * The owner commands this window sends: the same list the app's door judges by (`window/src/door_commands.zig`), read
 * from the node's manifest each start. Anything else the node answers never leaves the window from here either.
 */
const SENT = new Set(
  (JSON.parse(readFileSync(path.resolve(import.meta.dirname, "../../agent-api.json"), "utf8")).owner as { command: string; web: string }[])
    .filter((c) => c.web === "sent" || c.web === "asked")
    .map((c) => c.command),
);
/** What a page reads by GET: a walk's picture, and here the live events, which in the app come over its own line. */
const READS = new Set(["/owner/frame", "/owner/events"]);

/** What the app's door (`window/src/door.zig` `judge`) lets a page send: the sent commands by POST, and the reads by GET. */
export function sends(method: string | undefined, url: string): boolean {
  const at = url.split(/[?#]/)[0];
  if (method === "GET") return READS.has(at);
  if (method !== "POST" || !at.startsWith(`${OWNER}/`)) return false;
  return SENT.has(at.slice(OWNER.length + 1));
}

/** Refuses /owner requests that aren't this window's, or that the app's window would never send, before the proxy can sign them. */
function ownerDoor(): Plugin {
  const guard = (req: IncomingMessage, res: ServerResponse, next: () => void) => {
    if (!req.url?.startsWith(OWNER)) return next();
    if (fromThisWindow(req) && sends(req.method, req.url)) return next();
    res.statusCode = 403;
    res.setHeader("content-type", "application/json");
    const why = !hasKey(req)
      ? "open this window from the link its server printed: it carries the window's key"
      : fromThisWindow(req)
        ? "the window never sends this: only the owner's own tools (the SDK, unbrowse-node) do"
        : "the owner's door answers this window only";
    res.end(JSON.stringify({ error: why }));
  };
  /** The link with the key, after Vite's own: the one way into the window. */
  const tell = (server: { printUrls: () => void; resolvedUrls: { local: string[] } | null; config: { logger: { info: (m: string) => void } } }) => {
    const print = server.printUrls.bind(server);
    server.printUrls = () => {
      print();
      const local = server.resolvedUrls?.local[0];
      if (local) server.config.logger.info(`  \u001b[1m➜  Window:\u001b[22m ${local}#key=${KEY}`);
    };
  };
  return {
    name: "unbrowse-owner-door",
    // Added here, these run before Vite's own middleware, the proxy included.
    configureServer: (server) => {
      tell(server);
      server.middlewares.use(guard);
    },
    configurePreviewServer: (server) => {
      tell(server);
      server.middlewares.use(guard);
    },
  };
}

/**
 * /owner goes to the node with the owner's token, read fresh for each request: the node writes a new one every start.
 * The page never holds it.
 */
const owner = {
  [OWNER]: {
    target: nodeAddress(),
    changeOrigin: true,
    configure: (proxy: {
      on(event: "proxyReq", fn: (req: { setHeader: (k: string, v: string) => void; removeHeader: (k: string) => void }) => void): void;
      on(event: "proxyRes", fn: (res: IncomingMessage, req: IncomingMessage, out: ServerResponse) => void): void;
    }) => {
      // An event stream's headers go out at once, as the node sends them: held until its first event, the window
      // would wait for the node's keep-alive (up to 15 s) to learn it's connected.
      proxy.on("proxyRes", (res, _req, out) => {
        if (String(res.headers["content-type"]).startsWith("text/event-stream")) out.once("pipe", () => out.flushHeaders());
      });
      proxy.on("proxyReq", (req) => {
        req.removeHeader("origin");
        req.removeHeader("cookie");
        req.removeHeader(KEY_HEADER);
        const token = ownerToken();
        if (token) req.setHeader("authorization", `Bearer ${token}`);
        else req.removeHeader("authorization");
      });
    },
  },
};

export default defineConfig({
  plugins: [ownerDoor(), react()],
  resolve: { alias: { "@": path.resolve(import.meta.dirname, "src"), "unbrowse": path.join(SDK, "index.ts") } },
  clearScreen: false,
  // The SDK is served from its own source, beside the window: only its src, nothing else outside the window.
  server: { port: 1420, strictPort: true, proxy: owner, fs: { allow: [import.meta.dirname, SDK] } },
  preview: { port: 1421, strictPort: true, proxy: owner },
});
