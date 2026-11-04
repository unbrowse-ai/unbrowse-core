// How a host, a path and a URL go public (src/mask.js): the rules a report's route and page are kept by.
import { test } from "node:test";
import assert from "node:assert/strict";

import { maskHost, splitUrl, templatePath } from "../src/mask.js";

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
  assert.equal(maskHost("2001:db8::1", {}, { withPort: false }), "[ip]", "a bare IPv6 address, its last group not read as a port");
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
