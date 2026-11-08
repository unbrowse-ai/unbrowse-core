import { UnbrowseOwner, type EventStream, type OwnerEvents, type wire } from "unbrowse";
import { KEY_HEADER } from "./lib/door";
import { bridgeFetch, type Nanoui } from "./lib/bridge";

// The window's only way to the node: the SDK's owner client, over one of two lines.
//
// - In the Unbrowse app (nanoui's webview), /owner/* goes over the app's bridge (`bridgeFetch`): the app sends it on
//   with the owner's token, as its native screens do (unbrowse-node/window/src/web.zig).
// - In a browser, it goes to this page's own server, which passes it on with the owner's token (vite.config.ts) if it
//   carries the key from the link that server printed.
//
// Either way the token never reaches the page. Key material never crosses; the node signs, the window sees
// addresses, amounts and results.

const nanoui = (window as unknown as { nanoui?: Nanoui }).nanoui;

/** The window runs inside the Unbrowse app. */
export const inApp = nanoui !== undefined;

/**
 * The window's key, in a browser: from the link its server printed (`#key=…`), kept for this tab and taken out of the
 * address bar. The server signs nothing for a request without it. This runs on import, before App first reads the
 * address, so the link opens on the first screen rather than on a screen named "key=…".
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
