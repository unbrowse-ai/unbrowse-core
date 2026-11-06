import { expect, test } from "bun:test";
import { latestOnly, nodeUp } from "./live";

const read = (over: Partial<{ data: unknown; error: string | null; loading: boolean }> = {}) => ({ data: {}, error: null, loading: false, ...over });

test("a node that stops answering reads as down, though node_info was last read when it was up", () => {
  expect(nodeUp(read(), read())).toBe(true);
  expect(nodeUp(read(), read({ error: "connection refused" }))).toBe(false);
});

test("the window doesn't warn while it first asks", () => {
  expect(nodeUp(read({ data: null, loading: true }), read({ data: null, loading: true }))).toBe(true);
});

test("a node that never answered reads as down", () => {
  expect(nodeUp(read({ data: null, error: "no" }), read({ data: null, error: "no" }))).toBe(false);
});

test("an older read's answer never writes over a newer one's", () => {
  const order = latestOnly();
  const first = order.ask();
  const second = order.ask();
  expect(order.isLatest(second)).toBe(true);
  expect(order.isLatest(first)).toBe(false);
});
