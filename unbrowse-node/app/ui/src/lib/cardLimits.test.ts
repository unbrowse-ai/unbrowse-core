import { expect, test } from "bun:test";
import { limitArgs, removeArgs, spentToday } from "./cardLimits";

const form = { card: "visa", site: "shop.example", perPayment: "25", perDay: "" };

test("a limit with no day's amount takes one payment's", () => {
  expect(limitArgs(form)).toEqual({ args: { card: "visa", site: "shop.example", per_payment: 25, per_day: 25 } });
  expect(limitArgs({ ...form, perPayment: "1,200.50", perDay: "2,000" })).toEqual({ args: { card: "visa", site: "shop.example", per_payment: 1200.5, per_day: 2000 } });
});

test("a limit the node would refuse is said before anything is sent", () => {
  expect("error" in limitArgs({ ...form, card: " " })).toBe(true);
  expect("error" in limitArgs({ ...form, site: "" })).toBe(true);
  expect("error" in limitArgs({ ...form, perPayment: "0" })).toBe(true);
  expect("error" in limitArgs({ ...form, perPayment: "-5" })).toBe(true);
  expect("error" in limitArgs({ ...form, perPayment: "ten" })).toBe(true);
  expect("error" in limitArgs({ ...form, perDay: "10" })).toBe(true);
});

test("taking a limit away sends a payment's limit of zero", () => {
  expect(removeArgs({ card: "visa", site: "shop.example" })).toEqual({ card: "visa", site: "shop.example", per_payment: 0, per_day: 0 });
});

test("only today's spending counts against the day", () => {
  const now = Date.UTC(2026, 10, 7, 12);
  const today = Math.floor(now / 1000 / 86400);
  expect(spentToday({ day: today, spent: 12.5 }, now)).toBe(12.5);
  expect(spentToday({ day: today - 1, spent: 12.5 }, now)).toBe(0);
});
