import { bytesToHex, keccak256Hex } from "./keccak256.ts";

/**
 * Browser-native WebCrypto implementation of Unbrowse's signed-door protocol
 * (`unbrowse/request/v2` and `unbrowse/reply/v1`, exact parity with `unbrowse_core::signed`).
 *
 * The raw token never crosses the wire: every request carries `x-unbrowse-key` (Keccak-256),
 * `x-unbrowse-time`, `x-unbrowse-nonce`, and `x-unbrowse-signature` (HMAC-SHA256).
 * Every reply is verified against `x-unbrowse-reply`.
 */

export const KEY_HEADER = "x-unbrowse-key";
export const TIME_HEADER = "x-unbrowse-time";
export const NONCE_HEADER = "x-unbrowse-nonce";
export const SIGNATURE_HEADER = "x-unbrowse-signature";
export const REPLY_HEADER = "x-unbrowse-reply";

const encoder = new TextEncoder();

export function tokenKey(token: string): string {
  return keccak256Hex(`unbrowse/node-key\n${token}`);
}

export async function bodyHash(body: Uint8Array | string): Promise<string> {
  const bytes = typeof body === "string" ? encoder.encode(body) : body;
  const digest = await globalThis.crypto.subtle.digest("SHA-256", bytes as BufferSource);
  return bytesToHex(new Uint8Array(digest));
}

async function hmacSha256(token: string, parts: string[]): Promise<string> {
  const key = await globalThis.crypto.subtle.importKey(
    "raw",
    encoder.encode(token),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"]
  );
  const sig = await globalThis.crypto.subtle.sign("HMAC", key, encoder.encode(parts.join("\n")));
  return bytesToHex(new Uint8Array(sig));
}

export function addressOf(urlInput: string | URL): { authority: string; target: string } {
  const url = typeof urlInput === "string" ? new URL(urlInput) : urlInput;
  const host = url.hostname.toLowerCase();
  const port = url.port || (url.protocol === "https:" ? "443" : "80");
  const path = url.pathname || "/";
  const target = url.search ? `${path}${url.search}` : path;
  return { authority: `${host}:${port}`, target };
}

export function randomNonce(byteCount = 16): string {
  const bytes = new Uint8Array(byteCount);
  globalThis.crypto.getRandomValues(bytes);
  return bytesToHex(bytes);
}

export async function requestMAC(params: {
  token: string;
  method: string;
  authority: string;
  target: string;
  body: Uint8Array | string;
  time: number;
  nonce: string;
}): Promise<string> {
  const hash = await bodyHash(params.body);
  return hmacSha256(params.token, [
    "unbrowse/request/v2",
    params.method.toUpperCase(),
    params.authority.toLowerCase(),
    params.target,
    hash,
    String(params.time),
    params.nonce,
  ]);
}

export async function replyMAC(params: {
  token: string;
  status: number;
  bodyHashHex: string;
  nonce: string;
}): Promise<string> {
  return hmacSha256(params.token, [
    "unbrowse/reply/v1",
    String(params.status),
    params.bodyHashHex,
    params.nonce,
  ]);
}

export function sameHex(a: string, b: string): boolean {
  const lhs = a.trim().toLowerCase();
  const rhs = b.trim().toLowerCase();
  if (lhs.length !== rhs.length) return false;
  let diff = 0;
  for (let i = 0; i < lhs.length; i++) {
    diff |= lhs.charCodeAt(i) ^ rhs.charCodeAt(i);
  }
  return diff === 0;
}

export async function signedHeaders(params: {
  token: string;
  method: string;
  url: string | URL;
  body: Uint8Array | string;
  time?: number;
  nonce?: string;
}): Promise<{ headers: Record<string, string>; nonce: string }> {
  const { authority, target } = addressOf(params.url);
  const time = params.time ?? Math.floor(Date.now() / 1000);
  const nonce = params.nonce ?? randomNonce();
  const signature = await requestMAC({
    token: params.token,
    method: params.method,
    authority,
    target,
    body: params.body,
    time,
    nonce,
  });
  return {
    nonce,
    headers: {
      [KEY_HEADER]: tokenKey(params.token),
      [TIME_HEADER]: String(time),
      [NONCE_HEADER]: nonce,
      [SIGNATURE_HEADER]: signature,
    },
  };
}

export async function verifyReply(params: {
  token: string;
  status: number;
  replySignature: string | null;
  body: Uint8Array | string;
  nonce: string;
}): Promise<boolean> {
  if (!params.replySignature) return false;
  const expected = await replyMAC({
    token: params.token,
    status: params.status,
    bodyHashHex: await bodyHash(params.body),
    nonce: params.nonce,
  });
  return sameHex(expected, params.replySignature);
}
