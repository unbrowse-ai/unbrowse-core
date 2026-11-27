/**
 * Pure TypeScript Keccak-256 (original Keccak 0x01 padding, NOT FIPS SHA3-256).
 * Matches `unbrowse_core::token_key` (`Keccak256("unbrowse/node-key\n" + token)`) byte-for-byte
 * with zero external dependencies.
 */

const MASK64 = 0xffffffffffffffffn;

const RC: readonly bigint[] = [
  0x0000000000000001n,
  0x0000000000008082n,
  0x800000000000808an,
  0x8000000080008000n,
  0x000000000000808bn,
  0x0000000080000001n,
  0x8000000080008081n,
  0x8000000000008009n,
  0x000000000000008an,
  0x0000000000000088n,
  0x0000000080008009n,
  0x000000008000000an,
  0x000000008000808bn,
  0x800000000000008bn,
  0x8000000000008089n,
  0x8000000000008003n,
  0x8000000000008002n,
  0x8000000000000080n,
  0x000000000000800an,
  0x800000008000000an,
  0x8000000080008081n,
  0x8000000000008080n,
  0x0000000080000001n,
  0x8000000080008008n,
];

const ROT: readonly bigint[] = [
  0n,
  1n,
  62n,
  28n,
  27n,
  36n,
  44n,
  6n,
  55n,
  20n,
  3n,
  10n,
  43n,
  25n,
  39n,
  41n,
  45n,
  15n,
  21n,
  8n,
  18n,
  2n,
  61n,
  56n,
  14n,
];

function rol64(x: bigint, s: bigint): bigint {
  if (s === 0n) return x;
  return ((x << s) | (x >> (64n - s))) & MASK64;
}

function keccakF1600(a: bigint[]): void {
  const c = new Array<bigint>(5);
  const d = new Array<bigint>(5);
  const b = new Array<bigint>(25);

  for (let round = 0; round < 24; round++) {
    for (let x = 0; x < 5; x++) {
      c[x] = a[x] ^ a[x + 5] ^ a[x + 10] ^ a[x + 15] ^ a[x + 20];
    }
    for (let x = 0; x < 5; x++) {
      d[x] = c[(x + 4) % 5] ^ rol64(c[(x + 1) % 5], 1n);
    }
    for (let i = 0; i < 25; i++) {
      a[i] ^= d[i % 5];
    }
    for (let y = 0; y < 5; y++) {
      for (let x = 0; x < 5; x++) {
        const idx = x + 5 * y;
        const newX = y;
        const newY = (2 * x + 3 * y) % 5;
        b[newX + 5 * newY] = rol64(a[idx], ROT[idx]);
      }
    }
    for (let y = 0; y < 5; y++) {
      const row = 5 * y;
      for (let x = 0; x < 5; x++) {
        a[row + x] = b[row + x] ^ (~b[row + ((x + 1) % 5)] & MASK64 & b[row + ((x + 2) % 5)]);
      }
    }
    a[0] ^= RC[round];
  }
}

export function keccak256Bytes(input: Uint8Array): Uint8Array {
  const rate = 136;
  const state = new Array<bigint>(25).fill(0n);

  const rem = input.length % rate;
  const padLen = rem === rate - 1 ? rate : rate - rem;
  const padded = new Uint8Array(input.length + padLen);
  padded.set(input);
  padded[input.length] ^= 0x01;
  padded[padded.length - 1] ^= 0x80;

  for (let offset = 0; offset < padded.length; offset += rate) {
    for (let lane = 0; lane < 17; lane++) {
      const base = offset + lane * 8;
      let word = 0n;
      for (let byte = 0; byte < 8; byte++) {
        word |= BigInt(padded[base + byte]) << BigInt(byte * 8);
      }
      state[lane] ^= word;
    }
    keccakF1600(state);
  }

  const out = new Uint8Array(32);
  for (let lane = 0; lane < 4; lane++) {
    const word = state[lane];
    for (let byte = 0; byte < 8; byte++) {
      out[lane * 8 + byte] = Number((word >> BigInt(byte * 8)) & 0xffn);
    }
  }
  return out;
}

export function bytesToHex(bytes: Uint8Array): string {
  let out = "";
  for (let i = 0; i < bytes.length; i++) {
    out += bytes[i].toString(16).padStart(2, "0");
  }
  return out;
}

export function keccak256Hex(input: Uint8Array | string): string {
  const bytes = typeof input === "string" ? new TextEncoder().encode(input) : input;
  return bytesToHex(keccak256Bytes(bytes));
}
