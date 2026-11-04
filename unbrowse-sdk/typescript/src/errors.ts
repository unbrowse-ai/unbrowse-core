import type { BrowserState } from "./types.js";

/** Every `code` an `UnbrowseError` carries: one per class below, then the ones a plain `UnbrowseError` carries. */
export type ErrorCode =
  | "bad_request"
  | "unauthorized"
  | "payment_required"
  | "forbidden"
  | "not_found"
  | "conflict"
  | "unprocessable"
  | "browser_missing"
  | "unavailable"
  | "unreachable"
  | "timeout"
  | "bad_gateway"
  | "bad_response"
  | "unsupported"
  | "start_failed"
  | `http_${number}`;

/**
 * Why a request failed: `code` names it (each class below says what its code means), `status` is the HTTP status the
 * node answered, and `body` what it said. The node answers `{ "error": "<why>" }`, so `code` is read from the status
 * unless the node names one (`browser_missing`). A few codes have no class of their own:
 *
 * - `bad_gateway` (502): something between this client and the node (a proxy) couldn't reach it
 * - `bad_response` (the answer's status): the node answered with something this client can't read: not JSON, or not
 *   the shape asked for
 * - `unsupported`: the node is from before what was asked. Status 0 when this client refused to send it; the answer's
 *   status when an older node had already run the request and answered in its older shape
 * - `start_failed` (status 0): the node on this machine started, or was found, but no client can use it: its program
 *   couldn't give an agent token, the client was closed while it started, or start.js wasn't there to load. A node
 *   that couldn't be found or brought up is `unreachable` (a `NodeConnectionError`), with what it wrote
 * - `http_<status>`: any other status the node answers with
 *
 * Status 0 means no answer came from the node: it wasn't reached, or this client refused before sending (no token,
 * an argument `checkBountyAmount` refuses, a tool name `selectTools` doesn't know).
 */
export class UnbrowseError extends Error {
  constructor(
    message: string,
    readonly status: number,
    /** Why, in one word: an `ErrorCode`, or a code from another version of this package. */
    readonly code: ErrorCode | (string & {}),
    readonly body?: unknown,
    /** `cause`: the error this one stands for (the failed fetch, the file that didn't read). */
    options?: { cause?: unknown },
  ) {
    super(message, options);
    // Each subclass is named for itself: `AuthenticationError`, `NotFoundError`, ...
    this.name = new.target.name;
  }
}

/*
 * One class per way a request fails, all `UnbrowseError`s, so a caller catches what it can handle and lets the rest
 * through: `catch (e) { if (e instanceof AuthenticationError) ... }`. `code` and `status` are the same as before.
 */

/** 400: a call the node couldn't run with these inputs; an owner command that failed. Status 0: an argument this client refused. */
export class BadRequestError extends UnbrowseError {}
/** 401: a key that is unknown, revoked or expired; on `/owner`, not the token the running node holds. Status 0: no token to send. */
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
  get browser(): BrowserState {
    const b = this.facts().browser;
    return b === "present" || b === "installing" ? b : "missing";
  }
  /** The parts missing: `program` (the browser program, for driving a page) and `chromium` (for any page). */
  get missing(): string[] {
    const m = this.facts().missing;
    return Array.isArray(m) ? m.map(String) : [];
  }
  /** How to get it, on the node's machine. */
  get install(): string {
    const i = this.facts().install;
    return typeof i === "string" ? i : "unbrowse browser install";
  }
  /** Whether the node fetches the browser itself the first time a goal needs it. */
  get fetchesBrowser(): boolean {
    return this.facts().fetch === true;
  }
  /** @deprecated The same as `fetchesBrowser` (legacy.ts). */
  get fetches(): boolean {
    return this.fetchesBrowser;
  }

  private facts(): BrowserFacts {
    return browserFacts(this.body);
  }
}
/** What a node without its browser says of it, in its answer's own fields: read by `BrowserMissingError` and the tools. */
export type BrowserFacts = { browser?: unknown; missing?: unknown; install?: unknown; fetch?: unknown };

/** The browser fields of an answer, or none when it isn't an object. */
export function browserFacts(body: unknown): BrowserFacts {
  return typeof body === "object" && body !== null ? body : {};
}

/** 503: the node is paused by its owner, or waiting for Keychain access. */
export class NodeUnavailableError extends UnbrowseError {}
/** Status 0: the node isn't running, or nothing answers at its address. */
export class NodeConnectionError extends UnbrowseError {}
/** Status 0: the node didn't answer in time. Also a `NodeConnectionError`. */
export class NodeTimeoutError extends NodeConnectionError {}

const CLASSES = {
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
} satisfies Partial<Record<ErrorCode, typeof UnbrowseError>>;

type ClassCode = keyof typeof CLASSES;

/** The error for a failure: the class its `code` names, else a plain `UnbrowseError`. */
export function errorFor(message: string, status: number, code: ErrorCode, body?: unknown, options?: { cause?: unknown }): UnbrowseError {
  const Cls: typeof UnbrowseError = isClassCode(code) ? CLASSES[code] : UnbrowseError;
  return new Cls(message, status, code, body, options);
}

/**
 * Whether `code` is one a class stands for, so a code the node names in its answer can say more than the status. Own
 * keys only: a code the node sends is never read as one of Object's (`constructor`, `toString`).
 */
export function isClassCode(code: unknown): code is ClassCode {
  return typeof code === "string" && Object.hasOwn(CLASSES, code);
}

const STATUS_CODES: Record<number, ErrorCode> = {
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
export function codeForStatus(status: number): ErrorCode {
  return Object.hasOwn(STATUS_CODES, status) ? (STATUS_CODES[status] as ErrorCode) : `http_${status}`;
}

/** The refusal when no agent token is set: status 0, since nothing is sent; an `AuthenticationError` by its code. */
export function noAgentToken(): UnbrowseError {
  return errorFor("no agent token: pass { token } or set UNBROWSE_AGENT_TOKEN (Unbrowse app, Wallet, New agent key)", 0, "unauthorized");
}
