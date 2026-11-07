import { expect, test } from "bun:test";
import type { Hands, HandsAsk } from "../core";
import { askTitle, handsNotice, pageless, payNote } from "./hands";

const ask = (over: Partial<HandsAsk> = {}): HandsAsk => ({ id: "1", site: "shop.example", why: "sign in", agent: "Claude Code", asked_at: 1, expires_at: 2, ...over });
const hands = (over: Partial<Hands> = {}): Hands => ({ browsers: [], asks: [], watching: null, ...over });
const pay = { card: "visa (card ending 4242)", merchant: "shop.example" };

test("a payment says the card and where it goes", () => {
  expect(askTitle(ask())).toBe("Claude Code asks you to sign in");
  expect(askTitle(ask({ pay }))).toBe("Claude Code wants to pay with visa (card ending 4242) on shop.example");
});

test("a checkout says to read the page, a route call its values", () => {
  expect(payNote(pay)).toContain("on the page below");
  expect(payNote({ ...pay, route: "buy a ticket" })).toContain("these values");
});

test("a route call's payment has no page to watch", () => {
  expect(pageless([ask({ pay })], "shop.example")).toBe(false);
  expect(pageless([ask({ pay: { ...pay, route: "buy a ticket" } })], "shop.example")).toBe(true);
  expect(pageless([ask({ pay: { ...pay, route: "buy a ticket" } })], "other.example")).toBe(false);
});

test("every other screen hears of an agent waiting first, then of a page held", () => {
  expect(handsNotice(null)).toBe(null);
  expect(handsNotice(hands())).toBe(null);
  const browsers = [{ site: "held.example", url: "https://held.example/", held: true, walk: "w" }];
  expect(handsNotice(hands({ browsers }))).toEqual({ word: "You have held.example's page", urgent: false });
  expect(handsNotice(hands({ browsers, asks: [ask()] }))).toEqual({ word: "Claude Code needs you on shop.example", urgent: true });
});
