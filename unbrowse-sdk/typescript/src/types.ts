/** Any JSON value: what a site answers is its own shape. */
export type Json = string | number | boolean | null | Json[] | { [key: string]: Json };

/** One of a route's inputs, by the name the page gave it. */
export type RouteInput = {
  name: string;
  /** The value the walk used, sent when the call leaves this input out. */
  default?: string | null;
  /** A password, one-time code or card number: typed by hand, never shown back. */
  secret?: boolean;
};

/**
 * A route: a website's own API call, learned once and replayed without a browser.
 * Local routes are this node's; network routes (`remote: true`) are served by another node and cost UNB.
 */
export type Route = {
  /** Pass this to `call`. A local route's name, or a network entry's 0x… hash. */
  id: string;
  site: string;
  /** What the route does, in the words of the goal it was learned for. */
  what: string;
  /** True for a route another node serves: calling it costs `fee` UNB and needs `pays: true`. */
  remote: boolean;
  method?: string;
  path?: string;
  /** The route changes something on the site (posts, buys, sends). Ask before calling it. */
  write?: boolean;
  /** Listed on the network, so other nodes can call it for a fee. */
  listed?: boolean;
  /** Learned by this node's owner. */
  yours?: boolean;
  inputs?: RouteInput[];
  /** Network routes: the contributing node's address and the fee per call, in UNB. */
  contributor?: string;
  fee?: number;
};

/** What the caller may do with a call that did not pass. */
export type Retry =
  /** Nothing that changes the site was sent: run it again as it was. */
  | "as_is"
  /** The site may hold the write: look at the site before running it again. */
  | "check_first"
  /** The write landed, or whether it landed is yours to settle: do not send it again. */
  | "never";

export type CallResult<T = Json> = {
  /** The call passed. A call that did not pass is still a reply, not a thrown error: read `retry`. */
  ok: boolean;
  ms: number;
  /** The site's answer, cut down if it is large. */
  data: T | null;
  error: string | null;
  /** UNB charged for this call (listed and network routes only; a failed call is never charged). */
  paidUnb: number | null;
  /** The site may now hold something this call wrote. The node never sends a failed write twice. */
  possibleCommit: boolean;
  retry: Retry | null;
  /** The call ran on another node. */
  remote: boolean;
};

export type CallOptions = {
  /** What the call spends on the site, in dollars. Above the key's threshold it waits for the owner's approval. */
  paysUsd?: number;
  /** The call spends money and you can't say how much; or, for a network route, you accept its UNB fee. */
  pays?: boolean;
  signal?: AbortSignal;
};

export type LearnRequest =
  /** Walk a page that shows the data. Put what you'd search for in its query: that value becomes the route's input. */
  | { url: string; goal: string; browsed?: false }
  /** Learn from what you did by hand in `browser()`. `url` names the site; leave it out for the last one browsed. */
  | { browsed: true; goal: string; url?: string };

export type LearnResult = {
  route: Route;
  /** How the node chose the request that answers the goal. */
  pickedBy: string;
  /** What the node noticed while learning from your browsing. */
  notes: string[];
};

/** A route that browsing has learned, as a browse reply names it. */
export type LearnedRoute = {
  routeId: string;
  what: string;
  /** The names to pass in `call`'s inputs. */
  inputs: string[];
  write: boolean;
};

export type BrowseReply = {
  /** The site the command ran on: one browser per site, in the site's own profile. */
  site: string;
  /** What the browser printed: a snapshot, a value, a confirmation. */
  output: string;
  /** Routes this browsing has learned so far. Call them instead of clicking through the flow again. */
  learned: LearnedRoute[];
  /** On `open` with a goal: a route that already does it. */
  routeForGoal: LearnedRoute | null;
  note: string | null;
};

export type Whoami = {
  /** The agent key's name. */
  agent: string;
  /** The agent key's address on the chain. */
  address: string;
  /** The node's name. */
  node: string;
};

/** A saved login, offered as a reference. The node never hands out the value. */
export type Login = {
  /** `vault:<site>:<account>` */
  ref: string;
  site: string;
};
