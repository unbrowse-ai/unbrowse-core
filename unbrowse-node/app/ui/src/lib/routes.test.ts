import { expect, test } from "bun:test";
import { mayDelete } from "./routes";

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
