import type { BrowseReply, LearnedRoute } from "./types.js";

/** What a browser needs of the client it drives the node through: `UnbrowseNode` is one. */
export type BrowseClient = {
  readonly session: string;
  browse(args: string[], opts: { site?: string; goal?: string; session?: string; signal?: AbortSignal; timeoutMs?: number }): Promise<BrowseReply>;
};

/** How `eval` and `askOwner` are given time: the node's own limits, and how much longer the request waits for its answer. */
const EVAL_TIMEOUT_GRACE_MS = 60_000;
const ASK_OWNER_DEFAULT_S = 300;
const ASK_OWNER_LONGEST_S = 1800;
const ASK_OWNER_GRACE_S = 30;

/** The node takes the ask's wait in whole seconds; this package's timeouts are milliseconds. */
const MS_PER_S = 1000;
const toSeconds = (ms: number) => Math.ceil(ms / MS_PER_S);

export type BrowserOptions = {
  /** What you're doing, e.g. "post a listing": the node names the routes it learns from this browsing after it. */
  goal?: string;
  /** Which site's browser to drive, when you pick up one already open. `open()` sets it. */
  site?: string;
  /** The browsing session, and so the tab, this browser drives. Defaults to the client's (`node.session`). */
  session?: string;
  /** Stops every command this browser sends from waiting once it aborts (an `askOwner` waits up to half an hour). */
  signal?: AbortSignal;
};

export type SnapshotOptions = {
  /** Only interactive elements (`-i`): the usual choice before clicking or filling. */
  interactive?: boolean;
  /** Drop empty structural nodes (`-c`). */
  compact?: boolean;
  /** How deep to go (`-d`). */
  depth?: number;
  /** Only under this CSS selector (`-s`). */
  selector?: string;
};

export type WaitFor =
  | number
  | string
  | { text: string; timeoutMs?: number }
  | { url: string; timeoutMs?: number }
  | { load: "load" | "domcontentloaded" | "networkidle"; timeoutMs?: number }
  | { fn: string; timeoutMs?: number };

export type GetWhat = "text" | "html" | "value" | "title" | "url" | "count" | "box" | "styles";

/** How `find` finds an element: by what a person sees of it. */
export type FindBy = "role" | "text" | "label" | "placeholder" | "alt" | "title" | "testid" | "first" | "last";
/** What `find` does with the element it found. */
export type FindAction = "click" | "fill" | "check" | "hover" | "text";

/** An element to find by what a person sees, and what to do with it (`find`). */
export type FindOptions = {
  by: FindBy;
  value: string;
  action: FindAction;
  /** What to fill, for `fill`. */
  actionValue?: string;
  /** Narrows a role by its accessible name. */
  name?: string;
  /** Match case and the whole text. */
  exact?: boolean;
};

/**
 * One site's browser on the node, driven by hand. A target is a ref from `snapshot()` (`@e3`) or a CSS selector.
 * Every method returns the node's reply: what the browser printed, and the routes this browsing has learned. Once a
 * route does what you're clicking through, call it instead (`node.call(route.routeId, inputs)`).
 *
 * Pages are the site's own, in the site's own profile on the node, so logins hold between steps and between runs. A
 * check only a person can pass goes to the owner with `askOwner`.
 */
export class Browser {
  /** The site this browser is on, once a page is open. */
  site: string;
  goal: string;
  /** The browsing session this browser drives: its own tab in the site's browser. */
  readonly session: string;
  /** Every route this browsing has learned, newest last. */
  readonly learned: LearnedRoute[] = [];
  /** The last reply's route for the goal, if `open` found one. */
  routeForGoal: LearnedRoute | null = null;
  private readonly signal: AbortSignal | undefined;

  constructor(
    private node: BrowseClient,
    opts: BrowserOptions = {},
  ) {
    this.signal = opts.signal;
    this.site = opts.site ?? "";
    this.goal = opts.goal ?? "";
    this.session = opts.session ?? node.session;
  }

  /** Any command the node's browser takes, word by word: `run("get", "attr", "@e2", "href")`. */
  async run(...args: string[]): Promise<BrowseReply> {
    return this.runWithTimeout(args);
  }

  private async runWithTimeout(args: string[], timeoutMs?: number): Promise<BrowseReply> {
    const reply = await this.node.browse(args, { site: this.site, goal: this.goal, session: this.session, signal: this.signal, timeoutMs });
    if (reply.site) this.site = reply.site;
    for (const r of reply.learned) {
      if (!this.learned.some((l) => l.routeId === r.routeId)) this.learned.push(r);
    }
    if (reply.routeForGoal || args[0] === "open") this.routeForGoal = reply.routeForGoal;
    return reply;
  }

  /** Open a page (a full http(s) URL). With a goal a route already does, the reply's `routeForGoal` names it. */
  open(url: string, opts: { goal?: string } = {}): Promise<BrowseReply> {
    if (opts.goal !== undefined) this.goal = opts.goal;
    return this.run("open", url);
  }

  /** The page as an accessibility tree, each element with a ref (`@e3`) to act on. */
  snapshot(opts: SnapshotOptions = {}): Promise<BrowseReply> {
    const args = ["snapshot"];
    if (opts.interactive) args.push("-i");
    if (opts.compact) args.push("-c");
    if (opts.depth !== undefined) args.push("-d", String(opts.depth));
    if (opts.selector) args.push("-s", opts.selector);
    return this.run(...args);
  }

  click(target: string): Promise<BrowseReply> {
    return this.run("click", target);
  }

  dblclick(target: string): Promise<BrowseReply> {
    return this.run("dblclick", target);
  }

  /** Clear the field and fill it. What you fill becomes a route input when the page sends it. */
  fill(target: string, text: string): Promise<BrowseReply> {
    return this.run("fill", target, text);
  }

  /** Type into the field, keeping what's there. */
  type(target: string, text: string): Promise<BrowseReply> {
    return this.run("type", target, text);
  }

  /** Press a key: `Enter`, `Tab`, `Control+a`. */
  press(key: string): Promise<BrowseReply> {
    return this.run("press", key);
  }

  /** Pick an option by value or visible label. */
  select(target: string, value: string): Promise<BrowseReply> {
    return this.run("select", target, value);
  }

  check(target: string): Promise<BrowseReply> {
    return this.run("check", target);
  }

  uncheck(target: string): Promise<BrowseReply> {
    return this.run("uncheck", target);
  }

  hover(target: string): Promise<BrowseReply> {
    return this.run("hover", target);
  }

  focus(target: string): Promise<BrowseReply> {
    return this.run("focus", target);
  }

  scroll(direction: "up" | "down" | "left" | "right", px?: number, opts: { selector?: string } = {}): Promise<BrowseReply> {
    const args = ["scroll", direction];
    if (px !== undefined) args.push(String(px));
    if (opts.selector) args.push("--selector", opts.selector);
    return this.run(...args);
  }

  scrollIntoView(target: string): Promise<BrowseReply> {
    return this.run("scrollintoview", target);
  }

  /** Upload files (paths on the node's machine) into a file input. */
  upload(target: string, ...files: string[]): Promise<BrowseReply> {
    return this.run("upload", target, ...files);
  }

  /** Read something off the page: `get("text", "@e1")`, `get("title")`, `get("url")`. */
  get(what: GetWhat, target?: string): Promise<BrowseReply> {
    return target ? this.run("get", what, target) : this.run("get", what);
  }

  /** An element's attribute. */
  attr(target: string, name: string): Promise<BrowseReply> {
    return this.run("get", "attr", target, name);
  }

  /** Whether an element is visible, enabled or checked. */
  is(state: "visible" | "enabled" | "checked", target: string): Promise<BrowseReply> {
    return this.run("is", state, target);
  }

  /**
   * Find an element by what a person sees and act on it: `find({ by: "label", value: "Email", action: "fill",
   * actionValue: "me@example.com" })`, `find({ by: "role", value: "button", action: "click", name: "Submit" })`.
   * `name` narrows a role by its accessible name; `exact` matches case and the whole text.
   */
  find(what: FindOptions): Promise<BrowseReply>;
  /** The same, in order: `find("label", "Email", "fill", "me@example.com")`. @deprecated Pass one `FindOptions` (legacy.ts). */
  find(by: FindBy, value: string, action: FindAction, actionValue?: string, opts?: { name?: string; exact?: boolean }): Promise<BrowseReply>;
  find(...given: [FindOptions] | [FindBy, string, FindAction, string?, { name?: string; exact?: boolean }?]): Promise<BrowseReply> {
    const f: FindOptions = given.length === 1 ? given[0] : { by: given[0], value: given[1], action: given[2], actionValue: given[3], ...given[4] };
    const args = ["find", f.by, f.value, f.action];
    if (f.actionValue !== undefined) args.push(f.actionValue);
    if (f.name !== undefined) args.push("--name", f.name);
    if (f.exact) args.push("--exact");
    return this.run(...args);
  }

  /** Wait for an element (selector or ref), a time in ms, text, a URL pattern, a load state or a JS condition. */
  wait(what: WaitFor): Promise<BrowseReply> {
    if (typeof what === "number") return this.run("wait", String(what));
    if (typeof what === "string") return this.run("wait", what);
    const args = ["wait"];
    if ("text" in what) args.push("--text", what.text);
    if ("url" in what) args.push("--url", what.url);
    if ("load" in what) args.push("--load", what.load);
    if ("fn" in what) args.push("--fn", what.fn);
    if (what.timeoutMs !== undefined) args.push("--timeout", String(what.timeoutMs));
    return this.run(...args);
  }

  back(): Promise<BrowseReply> {
    return this.run("back");
  }

  forward(): Promise<BrowseReply> {
    return this.run("forward");
  }

  reload(): Promise<BrowseReply> {
    return this.run("reload");
  }

  /**
   * Run JavaScript in the page; the reply's `output` is its result. A script has 30 s; `timeoutMs` gives it longer, up
   * to 300 000.
   */
  eval(js: string, opts: { timeoutMs?: number } = {}): Promise<BrowseReply> {
    if (opts.timeoutMs === undefined) return this.run("eval", js);
    return this.runWithTimeout(["eval", "--timeout", String(opts.timeoutMs), js], opts.timeoutMs + EVAL_TIMEOUT_GRACE_MS);
  }

  /** A screenshot, saved on the node's machine; the reply's `output` says where. */
  screenshot(opts: { path?: string; full?: boolean; annotate?: boolean } = {}): Promise<BrowseReply> {
    const args = ["screenshot"];
    if (opts.path) args.push(opts.path);
    if (opts.full) args.push("--full");
    if (opts.annotate) args.push("--annotate");
    return this.run(...args);
  }

  /**
   * Ask the owner to do something on this page only a person can: sign in when the vault has no login, enter a code,
   * pass a check. The page shows in the Unbrowse app, where the owner clicks and types on it; this waits until they
   * give it back (5 minutes, or `timeoutMs` up to 30) and the reply's `owner` says how it went. What they type never
   * reaches you; the session they earn stays in the site's profile, so your next step is signed in.
   */
  askOwner(why: string, opts: { timeoutMs?: number; /** @deprecated The same wait in seconds: use `timeoutMs` (legacy.ts). */ timeoutS?: number } = {}): Promise<BrowseReply> {
    const seconds = opts.timeoutMs !== undefined ? toSeconds(opts.timeoutMs) : opts.timeoutS;
    const args = ["ask_owner", why];
    if (seconds !== undefined) args.push("--timeout", String(seconds));
    // The node answers once the owner does: the request waits a little longer than the ask.
    return this.runWithTimeout(args, (Math.min(seconds ?? ASK_OWNER_DEFAULT_S, ASK_OWNER_LONGEST_S) + ASK_OWNER_GRACE_S) * MS_PER_S);
  }

  /** Close the site's browser. The node learns the flow first, while the browser still holds its session. */
  close(): Promise<BrowseReply> {
    return this.run("close");
  }
}
