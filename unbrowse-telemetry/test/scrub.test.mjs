// The scrub (src/scrub.js) on its own: the examples both sides must produce (../schema.json `reports.scrub_examples`),
// and what it counts.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { scrub } from "../src/scrub.js";

const shared = JSON.parse(readFileSync(new URL("../schema.json", import.meta.url), "utf8")).reports;

test("the scrub is the node's: the shared examples hold here, and scrubbing twice is scrubbing once", () => {
  for (const { in: text, out, private: hidden = [] } of shared.scrub_examples) {
    const got = scrub(text);
    assert.equal(got, out, text);
    for (const h of hidden) assert.ok(!got.includes(h), `${JSON.stringify(h)} left in ${JSON.stringify(got)}`);
  }
  // The relay's second pass never changes what the node already scrubbed.
  for (const { out } of shared.scrub_examples) assert.equal(scrub(out), out);
});

test("what a scrub masked is counted by kind, as the node's scrub counts it", () => {
  const tally = {};
  assert.equal(scrub("mail lewis@unbrowse.ai at https://me:pw@a.b.example.com/x/123456?y=1 password=hunter2 vault:x", tally), "mail [email] at https://*.example.com/x/{number} password=[secret] [vault]");
  assert.deepEqual(tally, { email: 1, query: 1, login: 1, subdomain: 1, number: 1, secret: 1, vault: 1 });
});

test("a secret's value runs to the next `&`, colons and slashes included; a %XX run that isn't UTF-8 stays as written", () => {
  assert.equal(scrub("token=abc:def/ghi&x=1"), "token=[secret]&x=1");
  assert.equal(scrub("path /a%ff b"), "path /a%ff b");
  assert.equal(scrub("q=caf%C3%A9 ok"), "q=café ok", "a run that is UTF-8 is decoded, then judged");
});
