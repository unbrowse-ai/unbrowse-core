import { UnbrowseOwner, type EventStream, type OwnerEvents, type wire } from "unbrowse";

// The window's only way to the node: the SDK's owner client, over one of two lines.
//
// - In the Unbrowse app (nanoui's webview), /owner/* goes over the app's bridge (`bridgeFetch`): the app sends it on
//   with the owner's token, as its native screens do (unbrowse-node/window/src/web.zig).
// - In a browser, it goes to this page's own server, which passes it on with the owner's token (vite.config.ts) if it
//   carries the key from the link that server printed.
//
// Either way the token never reaches the page. Key material never crosses; the node signs, the window sees
// addresses, amounts and results.

/** The app's bridge, present when the window runs inside the Unbrowse app. */
type Nanoui = {
  call: (method: string, ...args: unknown[]) => Promise<unknown>;
  on: (event: string, fn: (payload: any) => void) => () => void;
};
const nanoui = (window as unknown as { nanoui?: Nanoui }).nanoui;

/** The window runs inside the Unbrowse app. */
export const inApp = nanoui !== undefined;

type Reply = { id: number; status: number; body: string; base64: boolean };

const aborted = () => new DOMException("The request was aborted.", "AbortError");

/**
 * A `fetch` for /owner/* over the app's bridge. A request goes out as `Owner.request` and its answer comes back as an
 * `owner_reply` event; the node's events come back as `owner_event`, written into the stream the SDK reads as if the
 * node had sent it. The stream opens when the app's line to the node is up and ends when it drops, as the node's own
 * would.
 */
function bridgeFetch(bridge: Nanoui): typeof fetch {
  let next = 1;
  const waiting = new Map<number, (r: Reply) => void>();
  bridge.on("owner_reply", (r: Reply) => {
    waiting.get(r.id)?.(r);
    waiting.delete(r.id);
  });

  let up = false;
  let opened: (() => void)[] = [];
  const streams = new Set<ReadableStreamDefaultController<Uint8Array>>();
  const encoder = new TextEncoder();
  const open = () => {
    up = true;
    opened.splice(0).forEach((go) => go());
  };
  bridge.on("owner_event", ({ name, data }: { name: string; data: string }) => {
    if (name === "open") return open();
    if (name === "closed") {
      up = false;
      for (const c of streams) c.close();
      streams.clear();
      return;
    }
    const chunk = encoder.encode(`event: ${name}\n${data.split("\n").map((l) => `data: ${l}`).join("\n")}\n\n`);
    for (const c of streams) c.enqueue(chunk);
  });
  // A page that loads after the line came up missed its `open`.
  void bridge.call("Owner.connected").then((now) => now && open());

  return async (input, init) => {
    const url = new URL(input instanceof Request ? input.url : String(input), location.href);
    const signal = init?.signal ?? undefined;
    if (signal?.aborted) throw aborted();

    if (url.pathname === "/owner/events") {
      if (!up) {
        await new Promise<void>((resolve, reject) => {
          opened.push(resolve);
          signal?.addEventListener("abort", () => {
            opened = opened.filter((go) => go !== resolve);
            reject(aborted());
          });
        });
      }
      let controller!: ReadableStreamDefaultController<Uint8Array>;
      const body = new ReadableStream<Uint8Array>({
        start: (c) => void streams.add((controller = c)),
        cancel: () => void streams.delete(controller),
      });
      signal?.addEventListener("abort", () => {
        if (streams.delete(controller)) controller.error(aborted());
      });
      return new Response(body, { status: 200, headers: { "content-type": "text/event-stream" } });
    }

    const id = next++;
    const answered = new Promise<Reply>((resolve, reject) => {
      waiting.set(id, resolve);
      signal?.addEventListener("abort", () => {
        waiting.delete(id);
        reject(aborted());
      });
    });
    const body = typeof init?.body === "string" ? init.body : "";
    try {
      await bridge.call("Owner.request", id, init?.method ?? "GET", url.pathname + url.search, body);
    } catch (e) {
      waiting.delete(id);
      throw new TypeError(`the app refused the request: ${(e as Error).message}`);
    }
    const r = await answered;
    // Status 0: the app couldn't reach the node. A network error, as fetch would give.
    if (r.status === 0) throw new TypeError(r.body || "can't reach the node on this machine");
    const bytes = r.base64 ? Uint8Array.from(atob(r.body), (c) => c.charCodeAt(0)) : r.body;
    const type = r.base64 ? "image/jpeg" : "application/json";
    return new Response(r.status === 204 ? null : bytes, { status: r.status, headers: { "content-type": type } });
  };
}

const KEY_HEADER = "x-unbrowse-window";

/**
 * The window's key, in a browser: from the link its server printed (`#key=…`), kept for this tab and taken out of the
 * address bar. The server signs nothing for a request without it.
 */
const windowKey: string | null = (() => {
  if (inApp) return null;
  const fromLink = new URLSearchParams(location.hash.slice(1)).get("key");
  if (fromLink) {
    try {
      sessionStorage.setItem("unbrowse-window-key", fromLink);
    } catch {
      // Storage refused: the key still holds for as long as the page stays open.
    }
    history.replaceState(null, "", location.pathname + location.search);
    return fromLink;
  }
  try {
    return sessionStorage.getItem("unbrowse-window-key");
  } catch {
    return null;
  }
})();

/** The window can reach the node: it runs in the app, or was opened from its server's link. */
export const hasKey = inApp || windowKey !== null;

const keyedFetch: typeof fetch = (input, init) => {
  const headers = new Headers(init?.headers);
  if (windowKey) headers.set(KEY_HEADER, windowKey);
  return fetch(input, { ...init, headers });
};

const owner = new UnbrowseOwner({ baseUrl: "", fetch: nanoui ? bridgeFetch(nanoui) : keyedFetch });

let stream: EventStream | null = null;
/** One line to the node's events for the whole window, opened on first use. */
const events = () => (stream ??= owner.events());

/** An owner command, by the node's name for it (`agent-api.json`). */
export type Command = keyof wire.OwnerCommandTypes;
/** What a command takes, and what it answers. */
export type ArgsOf<C extends Command> = wire.OwnerArgs<C>;
export type ResultOf<C extends Command> = wire.OwnerResult<C>;

/** Runs owner command `cmd`: its arguments and its answer are the node's own types, so a misspelt command or a wrong
 *  argument doesn't build. */
export const call = <C extends Command>(cmd: C, args?: ArgsOf<C>) => owner.command<ResultOf<C>>(cmd, args as Record<string, unknown> | undefined);
/** The newest picture of a walk, as a JPEG. */
export const frame = (walk: string) => owner.frame(walk);
/** Listens for node event `event`, with its payload as the node sends it; the answer stops listening. */
export const on = <K extends keyof OwnerEvents>(event: K, fn: (payload: OwnerEvents[K]) => void): (() => void) => events().on(event, fn);

/** What the owner is told when something fails: the node's message, never the SDK's class name ("BadRequestError: …"). */
export const said = (e: unknown) => (e instanceof Error ? e.message : String(e));

export type {
  Money,
  AddFunds,
  Earnings,
  EarningsLine,
  WalletRenew,
  OwnerNodes,
  WalletGrant,
  Activity,
  Agent,
  AgentSpend,
  BoardRow,
  EntryStanding,
  RouteEntries,
  CallEvent,
  ChainStatus,
  Deployment,
  Eye,
  Funding,
  Hands,
  HandsAsk,
  HandsBrowser,
  HandsInput,
  HandsPage,
  FrameNote,
  Identity,
  LinkStart,
  NodeInfo,
  OwnerLink,
  RouteChain,
  Scored,
  Session,
  Settings,
  ShareBlocked,
  ShareMode,
  ShareRoute,
  ShareStatus,
  Pricing,
  Site,
  Sort,
  UpdateStatus,
  Wallet,
  KeptRoute as Route,
  KeptRouteInput as RouteInput,
  OwnerCallResult as CallResult,
  VaultLogin as Login,
  VaultImport,
  Restored,
  Browsers,
} from "unbrowse";

/** What agents may pay with a card on a site without asking, and what went out on the day kept (spec §103). */
export type CardLimit = import("unbrowse").wire.CardLimit;

export const TERMS_URL = "https://github.com/unbrowse-ai/unbrowse-core/blob/main/TERMS.md";
export const PRIVACY_URL = "https://github.com/unbrowse-ai/unbrowse-core/blob/main/PRIVACY.md";
