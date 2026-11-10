import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import { assertDownloadedDigest } from './postinstall.js';

test('browser_postinstall_refuses_checksum_mismatch', () => {
  const bytes = Buffer.from('verified browser binary');
  const digest = createHash('sha256').update(bytes).digest('hex');
  assert.equal(assertDownloadedDigest(bytes, digest), digest);
  assert.throws(() => assertDownloadedDigest(Buffer.from('different bytes'), digest), /Refused: its SHA-256/);
  assert.throws(() => assertDownloadedDigest(bytes, ''), /no valid SHA-256/);
});
