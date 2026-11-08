import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import type { IncomingMessage, ServerResponse } from "node:http";
import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin, type ProxyOptions } from "vite";
import { nodeAddress, ownerToken } from "../../../unbrowse-sdk/typescript/src/local.ts";
import { fromThisWindow, hasKey, OWNER, sends } from "./owner-door.ts";
import { KEY_HEADER } from "./src/lib/door.ts";

const SDK = path.resolve(import.meta.dirname, "../../../unbrowse-sdk/typescript/src");

/**
 * This server's key, made fresh each start and printed only in the link it shows its owner. The page sends it back on
 * every /owner request: a port on this machine is open to every user and process on it, a printed link is not.
 */
const KEY = randomBytes(24).toString("hex");

/**
 * The owner commands this window sends: the same list the app's door judges by (`window/src/door_commands.zig`), read
 * from the node's manifest each start. Anything else the node answers never leaves the window from here either.
 */
const SENT = new Set(
  (JSON.parse(readFileSync(path.resolve(import.meta.dirname, "../../agent-api.json"), "utf8")).owner as { command: string; web: string }[])
    .filter((c) => c.web === "sent" || c.web === "asked")
    .map((c) => c.command),
);

/** Refuses /owner requests that aren't this window's, or that the app's window would never send, before the proxy can sign them. */
function ownerDoor(): Plugin {
  const guard = (req: IncomingMessage, res: ServerResponse, next: () => void) => {
    if (!req.url?.startsWith(OWNER)) return next();
    if (fromThisWindow(req, KEY) && sends(req.method, req.url, SENT)) return next();
    res.statusCode = 403;
    res.setHeader("content-type", "application/json");
    const why = !hasKey(req, KEY)
      ? "open this window from the link its server printed: it carries the window's key"
      : fromThisWindow(req, KEY)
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
 * /owner goes to the node with the owner's token, both read fresh for each request: the node writes a new token every
 * start, and may come back on another port. The page never holds the token.
 */
const owner: Record<string, ProxyOptions> = {
  [OWNER]: {
    target: nodeAddress(),
    changeOrigin: true,
    configure: (proxy) => {
      // Options given per request override the ones the proxy was made with: the address the node answers on now.
      // Vite calls web(req, res, options) on every request, with no callback.
      const web = proxy.web.bind(proxy) as (req: IncomingMessage, res: ServerResponse, opts: { target: string }) => void;
      Object.assign(proxy, { web: (req: IncomingMessage, res: ServerResponse, opts?: object) => web(req, res, { ...opts, target: nodeAddress() }) });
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
