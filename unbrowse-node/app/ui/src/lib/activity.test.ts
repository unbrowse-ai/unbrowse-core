import { expect, test } from "bun:test";
import type { Activity } from "../core";
import { amountText, resultWord, toCsv, unitOf } from "./activity";

const line = (over: Partial<Activity>): Activity => ({ at: 0, who: "you", site: "x.com", what: "w", kind: "call", result: "passed", ms: null, unb: null, tx: null, note: null, ...over }) as Activity;

test("a stake line's amount is UNB, every other line's USDC", () => {
  expect(unitOf({ kind: "stake" })).toBe("UNB");
  expect(unitOf({ kind: "pledge" })).toBe("UNB");
  expect(unitOf({ kind: "deposit" })).toBe("USDC");
  expect(amountText(line({ kind: "stake", unb: 5 }))).toBe("+5.00 UNB points");
  expect(amountText(line({ kind: "call", unb: -0.25 }))).toBe("-$0.25");
  expect(amountText(line({ kind: "call", unb: null }))).toBeNull();
});

test("an empty result reads as empty, not as a crash", () => {
  expect(resultWord("")).toBe("");
  expect(resultWord("passed")).toBe("Passed");
});

test("CSV quotes every field, a quote inside one doubled", () => {
  const csv = toCsv([line({ note: 'said "no", then left', unb: 1, kind: "stake" })]);
  const [head, row] = csv.split("\n");
  expect(head.startsWith("time,who,site")).toBe(true);
  expect(row).toContain('"said ""no"", then left"');
  expect(row).toContain('"UNB"');
});
