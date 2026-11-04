// Text as it may sit in an issue (src/text.js): nothing hidden, no control characters, within a length.
import { test } from "node:test";
import assert from "node:assert/strict";

import { cap, clean, stripInvisible } from "../src/text.js";

test("hidden characters go: zero-width, bidi controls and the byte-order mark", () => {
  assert.equal(stripInvisible("a​b‮c⁦d﻿e"), "abcde");
  assert.equal(stripInvisible("plain"), "plain");
});

test("clean drops control characters but newlines and tabs, and makes one line when asked", () => {
  assert.equal(clean("  a\u0007b\nc\td\u007f  ", { oneLine: false }), "ab\nc\td");
  assert.equal(clean("a\n\n\tb", { oneLine: true }), "a b");
  assert.equal(clean("​ x ‮", { oneLine: true }), "x");
});

test("cap keeps at most max characters, counted as code points, ending in an ellipsis when cut", () => {
  assert.equal(cap("abc", 3), "abc");
  assert.equal(cap("abcd", 3), "ab…");
  assert.equal(Array.from(cap("😀".repeat(5), 3)).length, 3, "an astral character is one character");
});
