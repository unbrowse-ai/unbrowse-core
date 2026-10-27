import { UnbrowseOwner, type EventStream, type OwnerEvents } from "@unbrowse/node";

// The window's only way to the node: the SDK's owner client. It sends to this page's own origin, where the server
// that serves the window passes /owner on to the node with the owner's token (vite.config.ts): the token never
// reaches the page. Key material never crosses either way; the node signs, the window sees addresses, amounts and
// results.

const KEY_HEADER = "x-unbrowse-window";

/**
 * The window's key: from the link its server printed (`#key=…`), kept for this tab and taken out of the address bar.
 * The server signs nothing for a request without it.
 */
const windowKey: string | null = (() => {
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

/** The window was opened from its server's link. Without the key the node can't be reached from here. */
export const hasKey = windowKey !== null;

const owner = new UnbrowseOwner({
  baseUrl: "",
  fetch: (input, init) => {
    const headers = new Headers(init?.headers);
    if (windowKey) headers.set(KEY_HEADER, windowKey);
    return fetch(input, { ...init, headers });
  },
});

let stream: EventStream | null = null;
/** One line to the node's events for the whole window, opened on first use. */
const events = () => (stream ??= owner.events());

export const call = <T>(cmd: string, args?: Record<string, unknown>) => owner.command<T>(cmd, args);
export const on = (event: keyof OwnerEvents, fn: () => void) => Promise.resolve(events().on(event, () => fn()));
/** A node event with its payload: what an agent's walk saw, a call leaving and answering. */
export const onPayload = <T>(event: keyof OwnerEvents, fn: (payload: T) => void) => Promise.resolve(events().on(event, (p) => fn(p as T)));

export type {
  Activity,
  Agent,
  AgentSpend,
  BoardRow,
  CallEvent,
  ChainStatus,
  Deployment,
  Eye,
  Identity,
  NodeInfo,
  Pending,
  RouteChain,
  Scored,
  Session,
  Settings,
  Site,
  Sort,
  Wallet,
  KeptRoute as Route,
  KeptRouteInput as RouteInput,
  OwnerCallResult as CallResult,
  VaultLogin as Login,
} from "@unbrowse/node";
