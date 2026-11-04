// The options a client of the agent API takes, and those for the node it starts: in a module of their own, so the
// client (client.ts) and the starting (start.ts, Node.js only) each read them without reading each other.

import type { TokenSource } from "./http.js";

export type UnbrowseNodeOptions = {
  /**
   * The agent token from the setup the Unbrowse app shows when it makes the key, or a function read for each request.
   * Defaults to `UNBROWSE_AGENT_TOKEN`.
   */
  token?: TokenSource;
  /** The node's address. Defaults to `UNBROWSE_NODE`, then http://127.0.0.1:7788. */
  baseUrl?: string;
  /** Per-request timeout. Defaults to 330 s: `do` may walk a page, and a call may heal by walking it again. */
  timeoutMs?: number;
  fetch?: typeof globalThis.fetch;
  /**
   * The browsing session this client's pages belong to: each session has its own tab in a site's browser on the node,
   * so agents browsing the same site at once each read and drive their own page, even on one key. Defaults to one
   * drawn fresh for this client; pass the same name to pick up a page another client of yours opened.
   */
  session?: string;
  /**
   * Node.js only: start the node on this machine on the first request, when none answers (or no token is given), as
   * `Unbrowse.start()` does with these options; `close()` stops it again. Off by default.
   */
  autoStart?: boolean | StartOptions;
};

/** The node process a client started (`Unbrowse.start`), which `close()` stops. @internal */
export type Started = { stop(): Promise<void> };

export type StartOptions = Omit<UnbrowseNodeOptions, "autoStart"> & {
  /** The node's home (`UNBROWSE_HOME`) for a node this starts. Defaults to the environment's, else `~/.unbrowse`. */
  home?: string;
  /** The port a node this starts listens on (`UNBROWSE_PORT`). Defaults to the home's `api_port`, else 7788. */
  port?: number;
  /** The `unbrowse-node` program. Defaults to `UNBROWSE_BIN`'s, else the one the platform package brought. */
  program?: string;
  /** How long to wait for a node this starts to answer and give a token, in ms. Defaults to 60 s. */
  readyTimeoutMs?: number;
  /** More environment for a node this starts (`UNBROWSE_BROWSER`, `UNBROWSE_SYSTEM_BROWSERS`, ...). */
  env?: Record<string, string | undefined>;
  /** Where a node this starts writes its log: `"ignore"` (the default: its last lines are kept for errors) or `"inherit"`. */
  output?: "ignore" | "inherit";
};

/** What a client needs of the node it found or started: its address, a token for it, and the process it started. @internal */
export type FoundNode = { baseUrl: string; token: TokenSource; started: Started | null };
