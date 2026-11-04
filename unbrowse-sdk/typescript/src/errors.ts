/**
 * Why a request failed. `code` is read from the HTTP status, since the node answers `{ "error": "<why>" }`:
 *
 * - `bad_request` (400): a call the node couldn't run with these inputs; an owner command that failed. Also status 0
 *   when this client refuses an argument before sending anything (`checkBountyAmount`)
 * - `unauthorized` (401): no token, or a key that is unknown, revoked or expired
 * - `payment_required` (402): a paid route this key isn't authorised for, past its cap, or over the owner's per-fetch maximum
 * - `forbidden` (403): the owner declined (or didn't answer in five minutes), or turned learning off
 * - `not_found` (404): no such route, owner command or walk picture; or nothing does the goal yet and no `url` was given
 * - `conflict` (409): routes on more than one site do the goal: give `url` to say which
 * - `unprocessable` (422): the browser or the learner couldn't do it; `message` says why
 * - `browser_missing` (422, named by the node): the goal needs the node's browser and the node has none (or the call
 *   said `browser: "never"`); `BrowserMissingError` says what's missing and how to get it
 * - `unavailable` (503): the node is paused by its owner, or waiting for Keychain access
 * - `unreachable` / `timeout` (status 0): the node isn't running, or didn't answer in time
 *
 * And, as a plain `UnbrowseError` with no class of its own:
 *
 * - `bad_gateway` (502): something between this client and the node (a proxy) couldn't reach it
 * - `bad_response` (the answer's status): the node answered with something that isn't JSON
 * - `unsupported` (status 0): the node is from before what was asked, so this client refused to send it
 * - `http_<status>`: any other status the node answers with
 *
 * Status 0 always means no answer came from the node: it wasn't reached, or this client refused before sending.
 */
export class UnbrowseError extends Error {
  constructor(
    message: string,
    readonly status: number,
    readonly code: string,
    readonly body?: unknown,
  ) {
    super(message);
    // Each subclass is named for itself: `AuthenticationError`, `NotFoundError`, ...
    this.name = new.target.name;
  }
}

/*
 * One class per way a request fails, all `UnbrowseError`s, so a caller catches what it can handle and lets the rest
 * through: `catch (e) { if (e instanceof AuthenticationError) ... }`. `code` and `status` are the same as before.
 */

/** 400: a call the node couldn't run with these inputs; an owner command that failed. */
export class BadRequestError extends UnbrowseError {}
/** 401: no token, or a key that is unknown, revoked or expired; on `/owner`, not the token the running node holds. */
export class AuthenticationError extends UnbrowseError {}
/** 402: a paid route this key isn't authorised for, past its cap, or over the owner's per-fetch maximum. */
export class PaymentRequiredError extends UnbrowseError {}
/** 403: the owner declined (or didn't answer in five minutes), or turned learning off. */
export class PermissionDeniedError extends UnbrowseError {}
/** 404: no such route, owner command or walk picture; or nothing does the goal yet and no `url` was given. */
export class NotFoundError extends UnbrowseError {}
/** 409: routes on more than one site do the goal: give `url` to say which. */
export class ConflictError extends UnbrowseError {}
/** 422: the browser or the learner couldn't do it; `message` says why. */
export class UnprocessableEntityError extends UnbrowseError {}
/**
 * 422 with the node's code `browser_missing`: what was asked needs the node's browser (to learn a page, or to drive one by
 * hand), and the node lacks it or the call said `browser: "never"`. Everything else works without it: search, calls of
 * routes the node holds or fetches, whoami. `install` says how to get it (`unbrowse browser install`); `fetches` is
 * whether the node fetches it by itself when a goal needs it. Also an `UnprocessableEntityError`, which is what code
 * written before the browser was optional catches.
 */
export class BrowserMissingError extends UnprocessableEntityError {
  /** The browser as the node saw it: `missing`, `installing` (fetching it now: try again in a minute) or `present`. */
  get browser(): "present" | "missing" | "installing" {
    const b = this.said().browser;
    return b === "present" || b === "installing" ? b : "missing";
  }
  /** The parts missing: `program` (the browser program, for driving a page) and `chromium` (for any page). */
  get missing(): string[] {
    const m = this.said().missing;
    return Array.isArray(m) ? m.map(String) : [];
  }
  /** How to get it, on the node's machine. */
  get install(): string {
    const i = this.said().install;
    return typeof i === "string" ? i : "unbrowse browser install";
  }
  /** Whether the node fetches the browser itself the first time a goal needs it. */
  get fetches(): boolean {
    return this.said().fetch === true;
  }

  /** What the node said about its browser, in its answer's own fields. */
  private said(): { browser?: unknown; missing?: unknown; install?: unknown; fetch?: unknown } {
    return typeof this.body === "object" && this.body !== null ? this.body : {};
  }
}
/** 503: the node is paused by its owner, or waiting for Keychain access. */
export class NodeUnavailableError extends UnbrowseError {}
/** Status 0: the node isn't running, or nothing answers at its address. */
export class NodeConnectionError extends UnbrowseError {}
/** Status 0: the node didn't answer in time. Also a `NodeConnectionError`. */
export class NodeTimeoutError extends NodeConnectionError {}

const CLASSES: Record<string, typeof UnbrowseError> = {
  bad_request: BadRequestError,
  unauthorized: AuthenticationError,
  payment_required: PaymentRequiredError,
  forbidden: PermissionDeniedError,
  not_found: NotFoundError,
  conflict: ConflictError,
  unprocessable: UnprocessableEntityError,
  browser_missing: BrowserMissingError,
  unavailable: NodeUnavailableError,
  unreachable: NodeConnectionError,
  timeout: NodeTimeoutError,
};

/** The error for a failure: the class its `code` names, else a plain `UnbrowseError`. */
export function errorFor(message: string, status: number, code: string, body?: unknown): UnbrowseError {
  return new (CLASSES[code] ?? UnbrowseError)(message, status, code, body);
}

/** Whether `code` is one a class stands for, so a code the node names in its answer can say more than the status. */
export function isClassCode(code: unknown): code is string {
  return typeof code === "string" && code in CLASSES;
}

const STATUS_CODES: Record<number, string> = {
  400: "bad_request",
  401: "unauthorized",
  402: "payment_required",
  403: "forbidden",
  404: "not_found",
  409: "conflict",
  422: "unprocessable",
  502: "bad_gateway",
  503: "unavailable",
};

/** The code an HTTP status stands for: `http_<status>` for one with no name here. */
export function codeForStatus(status: number): string {
  return STATUS_CODES[status] ?? `http_${status}`;
}

/** The refusal when no agent token is set, before anything is sent. */
export function noAgentToken(): UnbrowseError {
  return errorFor("no agent token: pass { token } or set UNBROWSE_AGENT_TOKEN (Unbrowse app, Wallet, New agent key)", 401, "unauthorized");
}
