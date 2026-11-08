import { describe, expect, test } from "bun:test";
import { canShare, isShared, mayDelete, onSite, rootHost, shareWords } from "./routes";

test("a route never listed has nothing to delist", () => {
  expect(mayDelete(null, false, false)).toBe(true);
  expect(mayDelete(undefined, false, true)).toBe(true);
});

test("a route the chain says is live waits for its delist", () => {
  expect(mayDelete(null, true, true)).toBe(false);
});

test("a stale or missing copy of the chain never frees a listed route", () => {
  expect(mayDelete({ live: true }, false, true)).toBe(false);
  expect(mayDelete({ live: false }, false, false)).toBe(false);
});

test("a route delisted, with the chain read to say so, may go", () => {
  expect(mayDelete({ live: false }, false, true)).toBe(true);
});

describe("onSite: a route is a site's by the whole host", () => {
  const route = (root: string, site = "x.com") => ({ root, site });
  test("the same host, with or without www", () => {
    expect(onSite(route("https://x.com/home"), "x.com")).toBe(true);
    expect(onSite(route("https://www.x.com/home"), "x.com")).toBe(true);
    expect(onSite(route("https://x.com/home"), "www.x.com")).toBe(true);
  });
  test("a host that only contains another is not it", () => {
    expect(onSite(route("https://box.com/files", "box.com"), "x.com")).toBe(false);
    expect(onSite(route("https://x.com.evil.example/", "x.com.evil.example"), "x.com")).toBe(false);
  });
  test("a root that isn't a URL falls back to the route's site", () => {
    expect(rootHost(route("not a url", "www.example.com"))).toBe("example.com");
  });
});

describe("share rules", () => {
  const base = { id: "r", site: "x.com", what: "w", share: null, passed: 0, days: 0 };
  test("every reason sharing is blocked says what to do", () => {
    for (const reason of [{ kind: "no_gas", have: 0, need: 1, message: "" }, { kind: "network_off" }, { kind: "locked" }, { kind: "no_settlement", error: "" }] as const) {
      const [status, word, note] = shareWords({ ...base, why: "blocked", reason });
      expect([status, word]).toEqual(["warn", "Waiting"]);
      expect(note).toBeTruthy();
    }
  });
  test("a listed route can't be switched from here, and counts as shared", () => {
    const listed = { ...base, why: "listed" as const };
    expect(canShare(listed)).toBe(false);
    expect(isShared(listed)).toBe(true);
  });
  test("a route kept off is not shared, and may be shared again", () => {
    const off = { ...base, share: false, why: "opted_out" as const };
    expect(canShare(off)).toBe(true);
    expect(isShared(off)).toBe(false);
  });
});
