import { expect, test } from "bun:test";
import { runningSet } from "./running";

test("a second press of a running action is refused, whatever ran since", () => {
  const r = runningSet();
  expect(r.start("deposit")).toBe(true);
  expect(r.start("claim")).toBe(true);
  expect(r.start("deposit")).toBe(false);
});

test("one action ending leaves the other running", () => {
  const r = runningSet();
  r.start("deposit");
  r.start("claim");
  expect(r.finish("claim")).toBe("deposit");
  expect(r.start("deposit")).toBe(false);
  expect(r.finish("deposit")).toBe(null);
  expect(r.start("deposit")).toBe(true);
});
