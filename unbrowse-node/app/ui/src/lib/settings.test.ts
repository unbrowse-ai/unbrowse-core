import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { KEEPING_CODES_COSTS, cardCodesCommand, settingsPatcher } from "./settings";

type S = { paused: boolean; share_routes: string; api_port: number };

/** A node that keeps what it is given, its reads and writes taking a turn of the event loop. */
function node(start: S) {
  const held = { now: start };
  const later = () => new Promise((r) => setTimeout(r, 0));
  return {
    held,
    patch: settingsPatcher<S>(
      async () => {
        await later();
        return { ...held.now };
      },
      async (s) => {
        await later();
        held.now = s;
      },
    ),
  };
}

test("a change made in a shell survives a save from the window", async () => {
  const n = node({ paused: false, share_routes: "used", api_port: 7788 });
  n.held.now = { ...n.held.now, share_routes: "off" };
  await n.patch({ paused: true });
  expect(n.held.now).toEqual({ paused: true, share_routes: "off", api_port: 7788 });
});

test("two quick changes both land", async () => {
  const n = node({ paused: false, share_routes: "used", api_port: 7788 });
  await Promise.all([n.patch({ paused: true }), n.patch({ api_port: 7799 })]);
  expect(n.held.now).toEqual({ paused: true, share_routes: "used", api_port: 7799 });
});

test("a failed save doesn't stop the next", async () => {
  let failing = true;
  const held: Partial<S> = {};
  const patch = settingsPatcher<S>(
    async () => ({ paused: false, share_routes: "used", api_port: 7788 }),
    async (s) => {
      if (failing) {
        failing = false;
        throw new Error("no");
      }
      Object.assign(held, s);
    },
  );
  await expect(patch({ paused: true })).rejects.toThrow("no");
  await patch({ api_port: 7799 });
  expect(held.api_port).toBe(7799);
});

test("keeping card security codes goes through its own command and says what it costs", () => {
  expect(cardCodesCommand(true)).toEqual({ cmd: "keep_card_codes", args: { on: true } });
  expect(cardCodesCommand(false)).toEqual({ cmd: "keep_card_codes", args: { on: false } });
  expect(KEEPING_CODES_COSTS).toContain("PCI DSS");
  // The node's own words, so the window, the web window and the CLI say the same.
  const node = readFileSync(new URL("../../../src/vault.rs", import.meta.url), "utf8");
  expect(node).toContain(KEEPING_CODES_COSTS);
});
