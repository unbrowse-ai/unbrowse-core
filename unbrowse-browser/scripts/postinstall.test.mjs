import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

test('browser_install_uses_only_the_signed_platform_package', () => {
  const packageJson = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'));
  const packer = readFileSync(new URL('../../.github/scripts/pack-platforms.sh', import.meta.url), 'utf8');
  const updater = readFileSync(new URL('../../unbrowse-node/app/src/update.rs', import.meta.url), 'utf8');
  assert.equal(packageJson.scripts?.postinstall, undefined);
  assert.match(packer, /"files": \["bin", "LICENSE"\]/);
  assert.match(packer, /browser\/bin\/agent-browser/);
  assert.match(packer, /browsers\[name\[len\("browser-"\):\]\] = package/);
  assert.match(updater, /tarball\(&client, reg, &p\.name, version, Some\(&p\.integrity\)\)/);
});
