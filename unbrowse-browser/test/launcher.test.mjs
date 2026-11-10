import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, readlinkSync, realpathSync } from 'node:fs';
import { chmod, copyFile, mkdir, mkdtemp, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { createHash } from 'node:crypto';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const repositoryRoot = dirname(dirname(fileURLToPath(import.meta.url)));
const launcherPath = join(repositoryRoot, 'bin', 'agent-browser.js');
const postinstallPath = join(repositoryRoot, 'scripts', 'postinstall.js');

async function runLauncher(t, { platform, arch, binaries, args }) {
  const packageRoot = await mkdtemp(join(tmpdir(), 'agent-browser-launcher-'));
  const binDirectory = join(packageRoot, 'bin');
  const copiedLauncherPath = join(binDirectory, 'agent-browser.js');
  const bootstrapPath = join(packageRoot, 'bootstrap.mjs');

  t.after(() => rm(packageRoot, { recursive: true, force: true }));

  await mkdir(binDirectory, { recursive: true });
  await writeFile(join(packageRoot, 'package.json'), '{"type":"module"}\n');
  await copyFile(launcherPath, copiedLauncherPath);
  await chmod(copiedLauncherPath, 0o755);
  await writeFile(
    bootstrapPath,
    `import { createRequire, syncBuiltinESMExports } from 'node:module';

const require = createRequire(import.meta.url);
const os = require('node:os');
os.platform = () => ${JSON.stringify(platform)};
os.arch = () => ${JSON.stringify(arch)};
syncBuiltinESMExports();

await import('./bin/agent-browser.js');
`,
  );
  for (const { name, marker } of binaries) {
    const fakeBinaryPath = join(binDirectory, name);
    await writeFile(
      fakeBinaryPath,
      `#!/bin/sh
printf '%s\\n' ${JSON.stringify(marker)} "$@"
`,
    );
    await chmod(fakeBinaryPath, 0o755);
  }

  return spawnSync(process.execPath, [bootstrapPath, ...args], {
    cwd: packageRoot,
    encoding: 'utf8',
  });
}

test('Windows ARM64 launcher uses the published x64 executable', async (t) => {
  const args = ['open', 'https://example.com'];
  const result = await runLauncher(t, {
    platform: 'win32',
    arch: 'arm64',
    binaries: [
      { name: 'agent-browser-win32-x64.exe', marker: 'x64-binary-ran' },
    ],
    args,
  });

  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stdout.trim().split('\n'), ['x64-binary-ran', ...args]);
  assert.doesNotMatch(result.stderr, /No binary found/);
});

test('Windows ARM64 launcher prefers an existing native executable', async (t) => {
  const args = ['--version'];
  const result = await runLauncher(t, {
    platform: 'win32',
    arch: 'arm64',
    binaries: [
      { name: 'agent-browser-win32-arm64.exe', marker: 'arm64-binary-ran' },
      { name: 'agent-browser-win32-x64.exe', marker: 'x64-binary-ran' },
    ],
    args,
  });

  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stdout.trim().split('\n'), ['arm64-binary-ran', ...args]);
});

test('Windows ARM64 launcher runs when only a source-built native executable exists', async (t) => {
  const args = ['snapshot'];
  const result = await runLauncher(t, {
    platform: 'win32',
    arch: 'arm64',
    binaries: [
      { name: 'agent-browser-win32-arm64.exe', marker: 'arm64-binary-ran' },
    ],
    args,
  });

  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stdout.trim().split('\n'), ['arm64-binary-ran', ...args]);
  assert.doesNotMatch(result.stderr, /No binary found/);
});

test('macOS ARM64 launcher keeps selecting the ARM64 executable', async (t) => {
  const args = ['--version'];
  const result = await runLauncher(t, {
    platform: 'darwin',
    arch: 'arm64',
    binaries: [
      { name: 'agent-browser-darwin-arm64', marker: 'arm64-binary-ran' },
    ],
    args,
  });

  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stdout.trim().split('\n'), ['arm64-binary-ran', ...args]);
});

// The install, run for real against a fake network: `https.get` answers the binary as `plan` says, the release's
// SHA256SUMS as `plan.sums` says (by default, listing the binary that works), and `npm prefix -g` names `prefix`. Each
// address asked for is written to stderr as `GET <url>`.
const BINARY = 'agent-browser-darwin-arm64';
const WORKS = '#!/bin/sh\necho agent-browser\n';
const sha256 = (text) => createHash('sha256').update(text).digest('hex');
const SUMS = `${sha256('another file')}  agent-browser-linux-x64\n${sha256(WORKS)}  ${BINARY}\n`;
const RELEASE = 'https://github.com/unbrowse-ai/unbrowse-core/releases/download/v0.0.1';

async function packageAt(t, root) {
  const top = await mkdtemp(join(tmpdir(), 'agent-browser-install-'));
  t.after(() => rm(top, { recursive: true, force: true }));
  const packageRoot = join(top, root);
  await mkdir(join(packageRoot, 'scripts'), { recursive: true });
  await mkdir(join(packageRoot, 'bin'), { recursive: true });
  await writeFile(join(packageRoot, 'package.json'), '{"type":"module","version":"0.0.1"}\n');
  await writeFile(join(packageRoot, 'bin', 'agent-browser.js'), '// the wrapper\n');
  await copyFile(postinstallPath, join(packageRoot, 'scripts', 'postinstall.js'));
  return { top, packageRoot, binary: join(packageRoot, 'bin', BINARY) };
}

async function install({ packageRoot }, plan, prefix = join(packageRoot, 'no-global')) {
  const bootstrapPath = join(packageRoot, 'bootstrap.mjs');
  await writeFile(
    bootstrapPath,
    `import { createRequire, syncBuiltinESMExports } from 'node:module';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';

const require = createRequire(import.meta.url);
const os = require('node:os');
const https = require('node:https');
const childProcess = require('node:child_process');
const whole = ${JSON.stringify(plan)};
os.platform = () => 'darwin';
os.arch = () => 'arm64';
https.get = (url, answer) => {
  const request = new EventEmitter();
  process.stderr.write('GET ' + url + '\\n');
  const sums = url.endsWith('/SHA256SUMS');
  const plan = sums ? (whole.sums ?? { body: ${JSON.stringify(SUMS)} }) : whole;
  setImmediate(() => {
    if (plan.refuse || (sums && whole.refuse)) return request.emit('error', new Error(plan.refuse ?? whole.refuse));
    const response = new PassThrough();
    response.statusCode = plan.status ?? 200;
    response.headers = plan.length === undefined ? {} : { 'content-length': String(plan.length) };
    answer(response);
    if (plan.cut) {
      response.write(plan.body);
      setImmediate(() => response.destroy(new Error('aborted')));
    } else {
      response.end(plan.body ?? '');
    }
  });
  return request;
};
const execSync = childProcess.execSync;
childProcess.execSync = (command, options) => (command === 'npm prefix -g' ? ${JSON.stringify(prefix)} + '\\n' : execSync(command, options));
syncBuiltinESMExports();

await import('./scripts/postinstall.js');
`,
  );
  return spawnSync(process.execPath, [bootstrapPath], { cwd: packageRoot, encoding: 'utf8' });
}

/** A global `agent-browser` link in `prefix`, pointing where npm points it. */
async function globalLink(prefix, target) {
  await mkdir(join(prefix, 'bin'), { recursive: true });
  const link = join(prefix, 'bin', 'agent-browser');
  await symlink(target, link);
  return link;
}

for (const [what, plan] of [
  ['a refused download', { status: 404, body: 'Not Found' }],
  ['a download the connection cut', { body: '#!/bin/sh\n', cut: true }],
  ['a download shorter than it said', { body: '#!/bin/sh\n', length: 4096 }],
  ['an answer that does not run', { body: '<html>a proxy page</html>' }],
]) {
  test(`${what} keeps no file, so the next install fetches it and never calls it ready`, async (t) => {
    const p = await packageAt(t, 'pkg');
    const failed = await install(p, plan);
    assert.equal(existsSync(p.binary), false, failed.stdout + failed.stderr);
    assert.doesNotMatch(failed.stdout, /Downloaded native binary/);

    const next = await install(p, { body: WORKS });
    assert.doesNotMatch(next.stdout, /Native binary ready/);
    assert.match(next.stdout, /Downloaded native binary/);
    assert.equal(readFileSync(p.binary, 'utf8'), WORKS);
  });
}

const asked = (result) => result.stderr.split('\n').filter((l) => l.startsWith('GET ')).map((l) => l.slice(4));

test("the binary and its checksums come from this repository's release of the package's version", async (t) => {
  const p = await packageAt(t, 'pkg');
  const result = await install(p, { body: WORKS });
  assert.deepEqual(asked(result), [`${RELEASE}/SHA256SUMS`, `${RELEASE}/${BINARY}`], result.stdout);
  assert.match(result.stdout, /SHA-256 checked/);
  assert.equal(readFileSync(p.binary, 'utf8'), WORKS);
});

test("a download whose SHA-256 isn't the release's is refused and kept nowhere, even one that runs", async (t) => {
  const p = await packageAt(t, 'pkg');
  const swapped = '#!/bin/sh\necho something else\n';
  const result = await install(p, { body: swapped });
  assert.equal(existsSync(p.binary), false, result.stdout);
  assert.equal(existsSync(`${p.binary}.download`), false);
  assert.match(result.stdout, new RegExp(`Refused: its SHA-256 is ${sha256(swapped)}, and the release lists ${sha256(WORKS)}`));
  assert.doesNotMatch(result.stdout, /Downloaded native binary/);
});

for (const [what, sums] of [
  ['a release with no SHA256SUMS', { status: 404, body: 'Not Found' }],
  ['a release whose SHA256SUMS lists no file for this machine', { body: `${sha256(WORKS)}  agent-browser-linux-x64\n` }],
  ['a SHA256SUMS that cannot be fetched', { refuse: 'no network here' }],
]) {
  test(`${what} is skipped, and nothing unchecked is fetched`, async (t) => {
    const p = await packageAt(t, 'pkg');
    const result = await install(p, { body: WORKS, sums });
    assert.deepEqual(asked(result), [`${RELEASE}/SHA256SUMS`], 'the binary itself is never asked for');
    assert.equal(existsSync(p.binary), false);
    assert.match(result.stdout, /Skipped the native binary: release v0\.0\.1 of unbrowse-ai\/unbrowse-core lists no SHA-256 for agent-browser-darwin-arm64/);
    assert.match(result.stdout, /npm run build:native/);
  });
}

test('a binary an old install left empty is fetched again, not called ready', async (t) => {
  const p = await packageAt(t, 'pkg');
  await writeFile(p.binary, '');
  const result = await install(p, { body: WORKS });
  assert.doesNotMatch(result.stdout, /Native binary ready/);
  assert.equal(readFileSync(p.binary, 'utf8'), WORKS);
});

test('a binary that runs is ready, and nothing is fetched', async (t) => {
  const p = await packageAt(t, 'pkg');
  await writeFile(p.binary, WORKS);
  const result = await install(p, { refuse: 'no network here' });
  assert.match(result.stdout, /Native binary ready/);
});

test('a failed download leaves the global link on the wrapper, which says what went wrong', async (t) => {
  const p = await packageAt(t, join('prefix', 'lib', 'node_modules', 'agent-browser'));
  const prefix = join(p.top, 'prefix');
  const wrapper = join('..', 'lib', 'node_modules', 'agent-browser', 'bin', 'agent-browser.js');
  const link = await globalLink(prefix, wrapper);
  await install(p, { status: 404, body: 'Not Found' }, prefix);
  assert.equal(readlinkSync(link), wrapper);
});

test('a project install leaves the global link alone', async (t) => {
  const p = await packageAt(t, join('project', 'node_modules', 'agent-browser'));
  const prefix = join(p.top, 'prefix');
  const wrapper = join('..', 'lib', 'node_modules', 'agent-browser', 'bin', 'agent-browser.js');
  const link = await globalLink(prefix, wrapper);
  await install(p, { body: WORKS }, prefix);
  assert.equal(existsSync(p.binary), true);
  assert.equal(readlinkSync(link), wrapper, "the global command doesn't move into one project's node_modules");
});

test('a global install that worked points the global link at the native binary', async (t) => {
  const p = await packageAt(t, join('prefix', 'lib', 'node_modules', 'agent-browser'));
  const prefix = join(p.top, 'prefix');
  const link = await globalLink(prefix, join('..', 'lib', 'node_modules', 'agent-browser', 'bin', 'agent-browser.js'));
  await install(p, { body: WORKS }, prefix);
  assert.equal(readlinkSync(link), realpathSync(p.binary));
});
