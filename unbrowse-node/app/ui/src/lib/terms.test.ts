import { expect, test } from "bun:test";
import { hasAnswer, keepsOff, termsDue } from "./terms";

test("the terms are due until the version the node carries is the one acknowledged", () => {
  expect(termsDue(null, "2026-11-01")).toBe(true);
  expect(termsDue("2026-10-29", "2026-11-01")).toBe(true);
  expect(termsDue("2026-11-01", "2026-11-01")).toBe(false);
});

test("a node older than the question asks nothing", () => {
  expect(termsDue(null, undefined)).toBe(false);
  expect(termsDue(null, "")).toBe(false);
});

test("an owner already off the network shows as off once settings arrive, with no choice made", () => {
  expect(keepsOff(null, false)).toBe(true);
  expect(keepsOff(null, true)).toBe(false);
  expect(keepsOff(null, undefined)).toBe(false);
});

test("the owner's own choice wins over what was kept", () => {
  expect(keepsOff(false, false)).toBe(false);
  expect(keepsOff(true, true)).toBe(true);
});

test("looking at the welcome screen records nothing", () => {
  expect(hasAnswer(false, null)).toBe(false);
  expect(hasAnswer(true, null)).toBe(true);
  expect(hasAnswer(false, true)).toBe(true);
});
