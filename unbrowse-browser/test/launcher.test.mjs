import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, readlinkSync, realpathSync } from 'node:fs';
import { chmod, copyFile, mkdir, mkdtemp, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { delimiter, dirname, join } from 'node:path';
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

// The install, run for real against a fake network and a fake `npm`: `https.get` answers as `plan` says and counts
// each fetch, and `npm prefix -g` names `prefix`.
const BINARY = 'agent-browser-darwin-arm64';
const WORKS = '#!/bin/sh\necho agent-browser\n';

async function packageAt(t, root, name = 'agent-browser') {
  const top = await mkdtemp(join(tmpdir(), 'agent-browser-install-'));
  t.after(() => rm(top, { recursive: true, force: true }));
  const packageRoot = join(top, root);
  await mkdir(join(packageRoot, 'scripts'), { recursive: true });
  await mkdir(join(packageRoot, 'bin'), { recursive: true });
  await writeFile(join(packageRoot, 'package.json'), JSON.stringify({ name, type: 'module', version: '0.0.1' }) + '\n');
  await writeFile(join(packageRoot, 'bin', 'agent-browser.js'), '// the wrapper\n');
  await copyFile(postinstallPath, join(packageRoot, 'scripts', 'postinstall.js'));
  return { top, packageRoot, binary: join(packageRoot, 'bin', BINARY) };
}

/** Runs the install; `fetches` is how many downloads it started. */
async function install({ packageRoot }, plan, prefix = join(packageRoot, 'no-global')) {
  const bootstrapPath = join(packageRoot, 'bootstrap.mjs');
  const fetchLog = join(packageRoot, 'fetches');
  const fakeBin = join(packageRoot, 'fake-bin');
  await rm(fetchLog, { force: true });
  await mkdir(fakeBin, { recursive: true });
  await writeFile(
    join(fakeBin, 'npm'),
    `#!/bin/sh
[ "$*" = "prefix -g" ] && printf '%s\\n' ${JSON.stringify(prefix)} && exit 0
exit 1
`,
  );
  await chmod(join(fakeBin, 'npm'), 0o755);
  await writeFile(
    bootstrapPath,
    `import { createRequire, syncBuiltinESMExports } from 'node:module';
import { EventEmitter } from 'node:events';
import { appendFileSync } from 'node:fs';
import { PassThrough } from 'node:stream';

const require = createRequire(import.meta.url);
const os = require('node:os');
const https = require('node:https');
const plan = ${JSON.stringify(plan)};
os.platform = () => 'darwin';
os.arch = () => 'arm64';
https.get = (url, answer) => {
  appendFileSync(${JSON.stringify(fetchLog)}, url + '\\n');
  const request = new EventEmitter();
  setImmediate(() => {
    if (plan.refuse) return request.emit('error', new Error(plan.refuse));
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
syncBuiltinESMExports();

await import('./scripts/postinstall.js');
`,
  );
  const result = spawnSync(process.execPath, [bootstrapPath], {
    cwd: packageRoot,
    encoding: 'utf8',
    env: { ...process.env, PATH: `${fakeBin}${delimiter}${process.env.PATH}` },
  });
  const fetches = existsSync(fetchLog) ? readFileSync(fetchLog, 'utf8').split('\n').filter(Boolean).length : 0;
  return { ...result, fetches };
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
    assert.equal(failed.fetches, 1);
    assert.equal(existsSync(p.binary), false, failed.stdout + failed.stderr);

    const next = await install(p, { body: WORKS });
    assert.equal(next.fetches, 1, 'the next install fetches again');
    assert.equal(readFileSync(p.binary, 'utf8'), WORKS);
  });
}

test('a binary an old install left empty is fetched again, not called ready', async (t) => {
  const p = await packageAt(t, 'pkg');
  await writeFile(p.binary, '');
  const result = await install(p, { body: WORKS });
  assert.equal(result.fetches, 1);
  assert.equal(readFileSync(p.binary, 'utf8'), WORKS);
});

test('a binary that runs is ready, and nothing is fetched', async (t) => {
  const p = await packageAt(t, 'pkg');
  await writeFile(p.binary, WORKS);
  const result = await install(p, { refuse: 'no network here' });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.fetches, 0);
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

for (const name of ['agent-browser', 'unbrowse-browser']) {
  test(`a global install of ${name} that worked points the global link at the native binary`, async (t) => {
    const p = await packageAt(t, join('prefix', 'lib', 'node_modules', name), name);
    const prefix = join(p.top, 'prefix');
    const link = await globalLink(prefix, join('..', 'lib', 'node_modules', name, 'bin', 'agent-browser.js'));
    await install(p, { body: WORKS }, prefix);
    assert.equal(readlinkSync(link), realpathSync(p.binary));
  });
}
