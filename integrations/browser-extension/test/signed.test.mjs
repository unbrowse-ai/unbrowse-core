import test from "node:test";
import assert from "node:assert/strict";
import http from "node:http";

import {
  KEY_HEADER,
  NONCE_HEADER,
  REPLY_HEADER,
  SIGNATURE_HEADER,
  TIME_HEADER,
  bodyHash,
  replyMAC,
  requestMAC,
  sameHex,
  tokenKey,
  verifyReply,
} from "../src/lib/signed.ts";
import { ExtensionNodeClient } from "../src/lib/node.ts";

const VEC_TOKEN = "unb_000000000000000000000000000000000000000000000000";
const VEC_NONCE = "00112233445566778899aabbccddeeff";
const REQUEST_VECTOR = "cdcc36e12c9a4077bb5da315826c623c3c3ca50927b0c6bc4b795ba45c03b767";
const REPLY_VECTOR = "e10b3b799411ad8e80d1811eabe612c092eabc800287749a5f2afbb03b3cb35d";

test("keccak256 token_key matches Rust vector", () => {
  assert.equal(tokenKey("tok"), "0d7754b49bec69cd9f8059ca68ae6ccbe9c94d48193c7563570389509a9a4dd6");
});

test("request and reply HMAC vectors match Rust unbrowse_core::signed", async () => {
  assert.equal(await bodyHash(""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
  const reqSig = await requestMAC({
    token: VEC_TOKEN,
    method: "post",
    authority: "127.0.0.1:7788",
    target: "/v1/do?x=1",
    body: '{"goal":"g"}',
    time: 1700000000,
    nonce: VEC_NONCE,
  });
  assert.equal(reqSig, REQUEST_VECTOR);

  const repSig = await replyMAC({
    token: VEC_TOKEN,
    status: 200,
    bodyHashHex: await bodyHash("{}"),
    nonce: VEC_NONCE,
  });
  assert.equal(repSig, REPLY_VECTOR);
  assert.equal(
    await verifyReply({
      token: VEC_TOKEN,
      status: 200,
      replySignature: repSig,
      body: "{}",
      nonce: VEC_NONCE,
    }),
    true
  );
  assert.equal(
    await verifyReply({
      token: VEC_TOKEN,
      status: 200,
      replySignature: repSig,
      body: '{"ok":false}',
      nonce: VEC_NONCE,
    }),
    false
  );
});

test("ExtensionNodeClient signs routes, collects still_working, and shares sessions", async () => {
  const agentToken = "unb_ext_agent_test_token_1234";
  const ownerToken = "unb_ext_owner_test_token_5678";
  const seen = [];
  let deferOnce = true;

  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", async () => {
      const body = Buffer.concat(chunks).toString("utf8");
      const addr = server.address();
      const port = typeof addr === "object" && addr ? addr.port : 0;
      const url = req.url || "/";
      seen.push({ method: req.method, url, body, hadAuth: Boolean(req.headers.authorization) });

      if (url === "/v1/health") {
        res.writeHead(200, { "content-type": "application/json" });
        res.end('{"ready":true}');
        return;
      }

      const token = url.startsWith("/owner/") ? ownerToken : agentToken;
      const key = String(req.headers[KEY_HEADER] || "");
      const time = Number(req.headers[TIME_HEADER] || 0);
      const nonce = String(req.headers[NONCE_HEADER] || "");
      const sig = String(req.headers[SIGNATURE_HEADER] || "");

      const expected = await requestMAC({
        token,
        method: req.method || "GET",
        authority: `127.0.0.1:${port}`,
        target: url,
        body,
        time,
        nonce,
      });

      let status = 200;
      let respBody = "{}";
      if (key !== tokenKey(token) || !sameHex(sig, expected)) {
        status = 401;
        respBody = '{"error":"bad signature"}';
      } else if (url === "/v1/whoami") {
        respBody = '{"agent":"first","browser":"present"}';
      } else if (url.startsWith("/v1/routes")) {
        respBody = JSON.stringify({
          routes: [
            { id: "rt_1", site: "github.com", what: "List issues", method: "GET", path: "/issues" },
            { id: "0xabc", remote: true, listed_as: { site: "crates.io", what: "Search crates" } },
          ],
        });
      } else if (url === "/v1/do") {
        if (deferOnce) {
          deferOnce = false;
          respBody = '{"how":"working","outcome":"still_working","ask":"ask_ext_1"}';
        } else {
          respBody = '{"how":"learned","result":{"ok":true,"data":{"count":42}}}';
        }
      } else if (url === "/owner/import_session") {
        respBody = '{"cookies":12}';
      } else if (url === "/owner/sessions") {
        respBody = '[{"host":"github.com","cookies":12}]';
      }

      const replySig = await replyMAC({
        token,
        status,
        bodyHashHex: await bodyHash(respBody),
        nonce,
      });
      res.writeHead(status, {
        "content-type": "application/json",
        [REPLY_HEADER]: replySig,
      });
      res.end(respBody);
    });
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const addr = server.address();
  const baseUrl = `http://127.0.0.1:${addr.port}`;

  try {
    const client = new ExtensionNodeClient({ nodeUrl: baseUrl, agentToken, ownerToken });
    const h = await client.health();
    assert.equal(h.ok, true);

    const routes = await client.searchRoutes("github.com");
    assert.equal(routes.length, 2);
    assert.equal(routes[1].site, "crates.io");
    assert.equal(routes[1].what, "Search crates");

    const doRes = await client.doGoal("list issues", "https://github.com/unbrowse-ai/unbrowse", {
      initialBackoffMs: 20,
    });
    assert.equal(doRes.how, "learned");

    const imported = await client.importSession("github.com");
    assert.equal(imported.cookies, 12);

    const sessions = await client.sessions();
    assert.equal(sessions.length, 1);
    assert.equal(sessions[0].host, "github.com");

    for (const req of seen) {
      assert.equal(req.hadAuth, false, "extension must never send raw Authorization header");
    }
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
});
