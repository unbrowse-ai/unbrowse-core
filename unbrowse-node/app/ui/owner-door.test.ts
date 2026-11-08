import { describe, expect, test } from "bun:test";
import { fromThisWindow, sends } from "./owner-door.ts";
import { KEY_HEADER } from "./src/lib/door.ts";

const SENT = new Set(["wallet", "add_funds"]);

describe("sends: what the browser door lets through, as the app's door does", () => {
  test.each([
    ["GET", "/owner/frame", true],
    ["GET", "/owner/frame?walk=abc", true],
    ["GET", "/owner/events", true],
    ["GET", "/owner/wallet", false],
    ["POST", "/owner/wallet", true],
    ["POST", "/owner/add_funds", true],
    // A command the window never sends.
    ["POST", "/owner/vault_export", false],
    // The app's door takes a POST's path as it is: a query or a fragment is a different path.
    ["POST", "/owner/wallet?x=1", false],
    ["POST", "/owner/wallet#x", false],
    ["POST", "/ownerx/wallet", false],
    ["POST", "/owner", false],
    ["PUT", "/owner/wallet", false],
    [undefined, "/owner/wallet", false],
  ] as const)("%s %s → %p", (method, url, want) => {
    expect(sends(method, url, SENT)).toBe(want);
  });
});

describe("fromThisWindow: the key, this machine's name, and the browser's word on where it came from", () => {
  const KEY = "k".repeat(48);
  const req = (headers: Record<string, string>) => ({ headers: { host: "localhost:1420", [KEY_HEADER]: KEY, ...headers } });

  test("this window's own request", () => {
    expect(fromThisWindow(req({}), KEY)).toBe(true);
    expect(fromThisWindow(req({ origin: "http://localhost:1420", "sec-fetch-site": "same-origin" }), KEY)).toBe(true);
  });
  test.each([
    ["no key", { [KEY_HEADER]: "" }],
    ["a wrong key", { [KEY_HEADER]: "x".repeat(48) }],
    ["a key of another length", { [KEY_HEADER]: "k" }],
    ["a site rebound onto this port", { host: "evil.example:1420" }],
    ["another origin", { origin: "https://evil.example" }],
    ["a cross-site request", { "sec-fetch-site": "cross-site" }],
  ])("refuses %s", (_, headers) => {
    expect(fromThisWindow(req(headers), KEY)).toBe(false);
  });
});
