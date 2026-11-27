import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { resolveNodeConfig } from "../src/lib/config.ts";
import {
  RaycastNodeClient,
  encodeQueryValue,
  formatResultMarkdown,
  indicatesResponseFailure,
} from "../src/lib/node.ts";
import {
  KEY_HEADER,
  NONCE_HEADER,
  REPLY_HEADER,
  SIGNATURE_HEADER,
  TIME_HEADER,
  bodyHash,
  replyMAC,
  requestMAC,
  tokenKey,
  verifyReply,
} from "../src/lib/signed.ts";

// Exact test vectors from `unbrowse-node/core/src/signed.rs`
const TOKEN = "unb_000000000000000000000000000000000000000000000000";
const EXPECTED_TOK_KEY = "0d7754b49bec69cd9f8059ca68ae6ccbe9c94d48193c7563570389509a9a4dd6";
const EXPECTED_REQUEST_MAC = "cdcc36e12c9a4077bb5da315826c623c3c3ca50927b0c6bc4b795ba45c03b767";
const EXPECTED_REPLY_MAC = "e10b3b799411ad8e80d1811eabe612c092eabc800287749a5f2afbb03b3cb35d";

test("keccak256 tokenKey matches Rust vector", () => {
  assert.equal(tokenKey("tok"), EXPECTED_TOK_KEY);
});

test("request and reply HMAC vectors match Rust unbrowse_core::signed", async () => {
  assert.equal(await bodyHash(""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
  const reqSig = await requestMAC({
    token: TOKEN,
    method: "post",
    authority: "127.0.0.1:7788",
    target: "/v1/do?x=1",
    body: '{"goal":"g"}',
    time: 1700000000,
    nonce: "00112233445566778899aabbccddeeff",
  });
  assert.equal(reqSig, EXPECTED_REQUEST_MAC);

  const hash = await bodyHash("{}");
  const repSig = await replyMAC({
    token: TOKEN,
    status: 200,
    bodyHashHex: hash,
    nonce: "00112233445566778899aabbccddeeff",
  });
  assert.equal(repSig, EXPECTED_REPLY_MAC);
  assert.equal(
    await verifyReply({
      token: TOKEN,
      status: 200,
      replySignature: EXPECTED_REPLY_MAC,
      body: "{}",
      nonce: "00112233445566778899aabbccddeeff",
    }),
    true,
  );
  assert.equal(
    await verifyReply({
      token: TOKEN,
      status: 200,
      replySignature: EXPECTED_REPLY_MAC,
      body: '{"tampered":true}',
      nonce: "00112233445566778899aabbccddeeff",
    }),
    false,
  );
});

test("resolveNodeConfig auto-discovers bridges/first, agent-0 fallback, owner.token, and preference overrides", () => {
  const root = mkdtempSync(join(tmpdir(), "unbrowse-raycast-cfg-"));
  try {
    mkdirSync(join(root, "bridges"), { recursive: true });
    writeFileSync(join(root, "bridges", "first"), "1\n", "utf8");
    writeFileSync(join(root, "bridges", "agent-1.token"), "ub_bridge_tok\n", "utf8");
    writeFileSync(join(root, "bridges", "agent-0.token"), "ub_fallback_tok\n", "utf8");
    writeFileSync(join(root, "owner.token"), "ub_owner_tok\n", "utf8");

    const fromBridge = resolveNodeConfig({ unbrowseDir: root }, {});
    assert.equal(fromBridge.agentToken, "ub_bridge_tok");
    assert.equal(fromBridge.agentTokenSource, "bridge-grant");
    assert.equal(fromBridge.ownerToken, "ub_owner_tok");
    assert.equal(fromBridge.ownerTokenSource, "owner-file");

    // Path traversal inside bridges/first must fall back to agent-0.token
    writeFileSync(join(root, "bridges", "first"), "../escape\n", "utf8");
    const safeFallback = resolveNodeConfig({ unbrowseDir: root }, {});
    assert.equal(safeFallback.agentToken, "ub_fallback_tok");
    assert.equal(safeFallback.agentTokenSource, "agent-0");

    // Explicit preference overrides everything
    const fromPref = resolveNodeConfig(
      { unbrowseDir: root, agentToken: "ub_pref_tok", ownerToken: "ub_pref_owner", nodeUrl: "http://127.0.0.1:9999/" },
      { UNBROWSE_AGENT_TOKEN: "ub_env_tok" },
    );
    assert.equal(fromPref.agentToken, "ub_pref_tok");
    assert.equal(fromPref.agentTokenSource, "preference");
    assert.equal(fromPref.ownerToken, "ub_pref_owner");
    assert.equal(fromPref.nodeUrl, "http://127.0.0.1:9999");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("RaycastNodeClient signs requests, encodes '+' as %2B, collects still_working, inspects write routes, and manages sessions", async () => {
  const agentToken = "ub_raycast_agent_0011223344556677";
  const ownerToken = "ub_raycast_owner_8899aabbccddeeff";
  const expectedAgentKey = tokenKey(agentToken);
  const expectedOwnerKey = tokenKey(ownerToken);

  let doCalls = 0;
  let lastSearchUrl = "";

  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", async () => {
      const body = Buffer.concat(chunks).toString("utf8");
      const url = req.url || "/";

      if (url === "/v1/health") {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ ok: true }));
        return;
      }

      if (url === "/v1/redirect") {
        res.writeHead(302, { location: "https://evil.example" });
        res.end();
        return;
      }

      // Raw token must never appear in Authorization
      assert.equal(req.headers.authorization, undefined);
      const nonce = String(req.headers[NONCE_HEADER] || "");
      const time = Number(req.headers[TIME_HEADER] || "0");
      const key = String(req.headers[KEY_HEADER] || "");
      const sig = String(req.headers[SIGNATURE_HEADER] || "");
      const isOwner = url.startsWith("/owner/");
      const tok = isOwner ? ownerToken : agentToken;
      assert.equal(key, isOwner ? expectedOwnerKey : expectedAgentKey);

      const addr = server.address();
      const port = typeof addr === "object" && addr ? addr.port : 80;
      const expectedSig = await requestMAC({
        token: tok,
        method: req.method || "GET",
        authority: `127.0.0.1:${port}`,
        target: url,
        body,
        time,
        nonce,
      });
      assert.equal(sig, expectedSig);

      const sendSigned = async (status, obj, tamper = false) => {
        const text = JSON.stringify(obj);
        const mac = await replyMAC({
          token: tok,
          status,
          bodyHashHex: await bodyHash(text),
          nonce,
        });
        res.writeHead(status, {
          "content-type": "application/json",
          [REPLY_HEADER]: tamper ? "0".repeat(64) : mac,
        });
        res.end(text);
      };

      if (url === "/v1/routes" || url.startsWith("/v1/routes?")) {
        if (url.startsWith("/v1/routes?")) lastSearchUrl = url;
        return sendSigned(200, {
          routes: [
            { id: "rt_local", site: "hn.algolia.com", what: "Search HN", method: "GET", write: false },
            { id: "rt_write", site: "example.com", what: "Post comment", method: "POST", write: true },
            { id: "rt_net", listed_as: { site: "docs.rs", what: "Search crates" } },
          ],
        });
      }

      if (url === "/v1/routes/rt_write/inspect") {
        // Real node's do_inspect omits `write` and puts it on `/v1/routes` listing.
        return sendSigned(200, {
          route: { id: "rt_write", site: "example.com", what: "Post comment", method: "POST" },
        });
      }

      if (url === "/v1/routes/rt_local/inspect") {
        return sendSigned(200, {
          route: { id: "rt_local", site: "hn.algolia.com", what: "Search HN", method: "GET" },
        });
      }

      if (url === "/v1/do") {
        doCalls += 1;
        if (doCalls === 1) {
          return sendSigned(200, { outcome: "still_working", ask: "ask_123" });
        }
        return sendSigned(200, {
          ok: true,
          how: "route",
          outcome: "answered",
          route_id: "rt_local",
          data: { hits: [{ title: "C++26" }] },
        });
      }

      if (url === "/v1/tampered") {
        return sendSigned(200, { ok: true }, true);
      }

      if (url === "/owner/sessions") {
        return sendSigned(200, { sessions: [{ host: "github.com", cookies: 4 }] });
      }

      if (url === "/owner/import_session") {
        const parsed = JSON.parse(body);
        return sendSigned(200, { host: parsed.host, cookies: 7 });
      }

      if (url === "/owner/forget_session") {
        return sendSigned(200, { ok: true });
      }

      return sendSigned(404, { error: "not found" });
    });
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const addr = server.address();
  const port = typeof addr === "object" && addr ? addr.port : 0;

  try {
    const client = new RaycastNodeClient({
      nodeUrl: `http://127.0.0.1:${port}`,
      agentToken,
      ownerToken,
    });

    assert.equal((await client.health()).ok, true);

    assert.equal(encodeQueryValue("C++"), "C%2B%2B");
    const routes = await client.searchRoutes("C++");
    assert.equal(lastSearchUrl, "/v1/routes?q=C%2B%2B");
    assert.equal(routes.length, 3);
    assert.equal(routes[2].remote, true);
    assert.equal(routes[2].site, "docs.rs");
    assert.equal(routes[2].what, "Search crates");

    const inspected = await client.inspectRoute("rt_local");
    assert.equal(inspected.site, "hn.algolia.com");
    assert.equal(await client.routeIsWrite("rt_write"), true);
    assert.equal(await client.routeIsWrite("rt_local"), false);

    const doRes = await client.doGoal("search C++", "https://news.ycombinator.com", { initialBackoffMs: 10 });
    assert.equal(doCalls, 2);
    assert.equal(indicatesResponseFailure(doRes), false);
    const md = formatResultMarkdown("Search C++", doRes);
    assert.match(md, /C\+\+26/);

    assert.equal(indicatesResponseFailure({ ok: false, error: "boom" }), true);
    assert.equal(indicatesResponseFailure({ result: { ok: false } }), true);

    const sessions = await client.sessions();
    assert.equal(sessions.length, 1);
    assert.equal(sessions[0].host, "github.com");

    const imported = await client.importSession("example.com");
    assert.equal(imported.cookies, 7);

    await client.forgetSession("example.com");

    await assert.rejects(
      () => client.signedRequest({ method: "GET", path: "/v1/redirect", token: agentToken }),
      /redirect/i,
    );
    await assert.rejects(
      () => client.signedRequest({ method: "GET", path: "/v1/tampered", token: agentToken }),
      /signature/i,
    );
  } finally {
    server.close();
  }
});
