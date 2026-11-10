import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import { assertPackageBinaryDigest } from './postinstall.js';

test('postinstall_trusts_the_hash_the_package_carries', () => {
  const bytes = Buffer.from('verified browser binary');
  const digest = createHash('sha256').update(bytes).digest('hex');
  const packageMetadata = { unbrowseBrowserSha256: digest, releaseChecksum: '0'.repeat(64) };
  assert.equal(assertPackageBinaryDigest(bytes, packageMetadata), digest);
  assert.throws(() => assertPackageBinaryDigest(Buffer.from('different bytes'), packageMetadata), /package carries/);
  assert.throws(() => assertPackageBinaryDigest(bytes, { releaseChecksum: digest }), /no valid SHA-256/);
});
