import { expect, test } from "bun:test";
import { askable, askAgainNote, leaving, withdrawReady } from "./withdraw";

const account = (deposit: number, pending_withdrawal: number, epoch = 10, withdraw_epoch = 12) => ({ deposit, pending_withdrawal, epoch, withdraw_epoch });
const said = (n: number) => n.toFixed(2);

test("a new request can ask only for what isn't already leaving", () => {
  expect(askable(account(30, 20))).toBe(10);
  expect(askable(account(30, 0))).toBe(30);
  expect(askable(account(5, 20))).toBe(0);
});

test("what completing pays is capped by what is left in the deposit", () => {
  expect(leaving(account(30, 20))).toBe(20);
  expect(leaving(account(5, 20))).toBe(5);
});

test("asking again says the two days start over for all of it", () => {
  expect(askAgainNote(account(30, 0), said)).toBe(null);
  expect(askAgainNote(account(30, 20), said)).toContain("starts the two days over for all of it");
  expect(askAgainNote(account(30, 20, 12), said)).toContain("complete it first");
});

test("a withdrawal is ready from the epoch the chain named", () => {
  expect(withdrawReady(account(30, 20, 11))).toBe(false);
  expect(withdrawReady(account(30, 20, 12))).toBe(true);
  expect(withdrawReady(account(30, 0, 12))).toBe(false);
});
