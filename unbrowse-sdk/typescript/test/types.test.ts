// The public records written out by hand for their docs (types.ts) are the node's records field for field: each is
// assigned both ways against its wire type here, so one drifting from agent-api.json fails to compile.
import { test } from "node:test";
import assert from "node:assert/strict";
import type * as W from "../src/generated.js";
import type { AnswerKind, BrowserState, Card, Cut, Login, Retry, RouteInput } from "../src/types.js";
import type { RequestSort, ScoredRequest, Sort, WalkEvent, Eye } from "../src/owner-types.js";

/** Compiles only when `A` and `B` are the same type. */
type Same<A, B> = [A] extends [B] ? ([B] extends [A] ? true : false) : false;
const same = <A, B>(yes: Same<A, B>) => yes;

test("the hand-written records are the wire's, field for field", () => {
  assert.equal(same<Login, W.Login>(true), true);
  assert.equal(same<Card, W.Card>(true), true);
  assert.equal(same<Cut, W.Cut>(true), true);
  assert.equal(same<Retry, W.Retry>(true), true);
  assert.equal(same<BrowserState, W.BrowserState>(true), true);
  assert.equal(same<AnswerKind, W.AnswerField["kind"]>(true), true);
  // An input's default and secret are optional here, for a node from before them; its fields are the wire's.
  assert.equal(same<Required<RouteInput>, Required<W.RouteInput>>(true), true);
});

test("the earlier names of the walk's event types are the same types", () => {
  assert.equal(same<Sort, RequestSort>(true), true);
  assert.equal(same<Eye, WalkEvent>(true), true);
  const scored: ScoredRequest = { index: 1, method: "GET", host: "x.example", path: "/", score: 0.5, noise: false };
  assert.equal(scored.score, 0.5);
});
