// The errors a request fails with: one class per code, each named for itself, and what a BrowserMissingError reads from
// the node's answer, however much of it the node sent.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  AuthenticationError,
  BadRequestError,
  BrowserMissingError,
  ConflictError,
  NodeConnectionError,
  NodeTimeoutError,
  NodeUnavailableError,
  NotFoundError,
  PaymentRequiredError,
  PermissionDeniedError,
  UnbrowseError,
  UnprocessableEntityError,
  codeForStatus,
  errorFor,
  isClassCode,
  noAgentToken,
  type ErrorCode,
} from "../src/errors.js";

test("each code is its own class, named for itself, and every one an UnbrowseError", () => {
  const classes: [ErrorCode, typeof UnbrowseError][] = [
    ["bad_request", BadRequestError],
    ["unauthorized", AuthenticationError],
    ["payment_required", PaymentRequiredError],
    ["forbidden", PermissionDeniedError],
    ["not_found", NotFoundError],
    ["conflict", ConflictError],
    ["unprocessable", UnprocessableEntityError],
    ["browser_missing", BrowserMissingError],
    ["unavailable", NodeUnavailableError],
    ["unreachable", NodeConnectionError],
    ["timeout", NodeTimeoutError],
  ];
  for (const [code, Cls] of classes) {
    const e = errorFor("why", 400, code, { error: "why" });
    assert.ok(e instanceof Cls && e instanceof UnbrowseError && e instanceof Error, code);
    assert.deepEqual([e.name, e.code, e.status, e.message], [Cls.name, code, 400, "why"]);
    assert.ok(isClassCode(code));
  }
  assert.ok(errorFor("", 0, "timeout") instanceof NodeConnectionError, "a timeout is also a connection error");
  assert.ok(errorFor("", 422, "browser_missing") instanceof UnprocessableEntityError, "as code from before the browser was optional catches it");
});

test("a code with no class is a plain UnbrowseError", () => {
  for (const code of ["bad_gateway", "bad_response", "unsupported", "start_failed", "http_418"] as const) {
    const e = errorFor("why", 0, code);
    assert.equal(Object.getPrototypeOf(e), UnbrowseError.prototype, code);
    assert.equal(e.name, "UnbrowseError");
    assert.equal(isClassCode(code), false);
  }
  assert.equal(isClassCode(undefined), false);
  // Codes come from the node's answers: Object's own names are never read as classes.
  for (const code of ["constructor", "toString", "__proto__", "hasOwnProperty"]) assert.equal(isClassCode(code), false, code);
  assert.equal(isClassCode(404), false);
});

test("a status reads as its code, and one with no name here as http_<status>", () => {
  assert.deepEqual(
    [400, 401, 402, 403, 404, 409, 422, 502, 503, 418, 500].map(codeForStatus),
    ["bad_request", "unauthorized", "payment_required", "forbidden", "not_found", "conflict", "unprocessable", "bad_gateway", "unavailable", "http_418", "http_500"],
  );
});

test("a BrowserMissingError reads what the node said of its browser", () => {
  const e = errorFor("needs the browser", 422, "browser_missing", { browser: "installing", missing: ["chromium", 2], install: "unbrowse browser install --now", fetch: true });
  assert.ok(e instanceof BrowserMissingError);
  assert.equal(e.browser, "installing");
  assert.deepEqual(e.missing, ["chromium", "2"]);
  assert.equal(e.install, "unbrowse browser install --now");
  assert.equal(e.fetchesBrowser, true);
  assert.equal(e.fetches, true, "the earlier name reads the same");
});

test("a BrowserMissingError with little or nothing said reads as missing, with the usual way to get it", () => {
  for (const body of [undefined, null, "a text answer", {}, { browser: "elsewhere", missing: "chromium", install: 3, fetch: "yes" }]) {
    const e = new BrowserMissingError("needs the browser", 422, "browser_missing", body);
    assert.equal(e.browser, "missing", JSON.stringify(body));
    assert.deepEqual(e.missing, []);
    assert.equal(e.install, "unbrowse browser install");
    assert.equal(e.fetchesBrowser, false);
  }
  assert.equal(new BrowserMissingError("", 422, "browser_missing", { browser: "present" }).browser, "present");
});

test("no agent token is refused as unauthorized with status 0, since nothing was sent, saying where a token comes from", () => {
  const e = noAgentToken();
  assert.ok(e instanceof AuthenticationError);
  assert.deepEqual([e.status, e.code], [0, "unauthorized"]);
  assert.match(e.message, /UNBROWSE_AGENT_TOKEN.*New agent key/);
});

test("an error keeps what it stands for as its cause", () => {
  const why = new Error("ECONNREFUSED");
  const e = errorFor("couldn't reach the node", 0, "unreachable", undefined, { cause: why });
  assert.equal(e.cause, why);
  assert.equal(errorFor("x", 0, "unreachable").cause, undefined);
});
