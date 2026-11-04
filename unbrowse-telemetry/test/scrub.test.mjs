// The scrub (src/scrub.js) on its own: the examples both sides must produce (../schema.json `reports.scrub_examples`),
// what it counts, and the host and path rules a report's route and page go public by.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { maskHost, scrub, splitUrl, templatePath } from "../src/scrub.js";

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

test("a host keeps only the site's own name: subdomains are *, machines [internal], addresses [ip]", () => {
  const cases = [
    ["api.github.com", "*.github.com"],
    ["GitHub.com.", "github.com"],
    ["a.b.example.co.uk", "*.example.co.uk"],
    ["example.co.uk", "example.co.uk"],
    ["api.github.com:443", "*.github.com"],
    ["github.com:80", "github.com"],
    ["github.com:8080", "[internal]"],
    ["localhost", "[internal]"],
    ["localhost:3000", "[internal]"],
    ["a..b.com", "[internal]"],
    ["10.0.0.1", "[ip]"],
    ["10.0.0.1:8080", "[ip]"],
    ["[2001:db8::1]", "[ip]"],
    ["*.github.com", "*.github.com"],
    ["[internal]", "[internal]"],
  ];
  for (const [host, kept] of cases) assert.equal(maskHost(host), kept, host);
  assert.equal(maskHost("2001:db8::1", {}, false), "[ip]", "a bare IPv6 address, its last group not read as a port");
});

test("a path keeps templates, masks, versions and plain words; anything else is {number} or {id}", () => {
  const cases = [
    ["/repos/firecrawl/firecrawl", "/repos/firecrawl/firecrawl"],
    ["/v2/users/{id}/orders", "/v2/users/{id}/orders"],
    ["/users/12345678", "/users/{number}"],
    ["/in/john-smith-1a2b3c", "/in/{id}"],
    ["/lewis-th4m/settings", "/{id}/settings"],
    ["/a/[ip]/b", "/a/[ip]/b"],
    [`/${"a".repeat(32)}`, `/${"a".repeat(32)}`],
    [`/${"a".repeat(33)}`, "/{id}"],
    ["/Users", "/{id}"],
    ["/", "/"],
  ];
  for (const [path, kept] of cases) assert.equal(templatePath(path), kept, path);
});

test("a URL splits into scheme, host, path and the rest, or not at all", () => {
  assert.deepEqual(splitUrl("https://me@x.com/a/b?q=1#f"), { scheme: "https", host: "me@x.com", path: "/a/b", rest: "?q=1#f" });
  assert.deepEqual(splitUrl("wss://x.com"), { scheme: "wss", host: "x.com", path: "", rest: "" });
  assert.equal(splitUrl("x.com/a"), null);
});
