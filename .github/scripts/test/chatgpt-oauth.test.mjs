import assert from 'node:assert/strict';
import { test } from 'node:test';
import worker, { ActionsRunBudget, ChatGPTSession } from '../../ci-oauth/worker.mjs';

const URL = 'https://example.com/v1/chatgpt-access';
const KEY = 'fixture-access-key';
const request = (token) => new Request(URL, { method: 'POST', headers: { Authorization: `Bearer ${token}` } });

function storage(seed) {
  const values = new Map(seed ? [['oauth', seed]] : []);
  return { get: async (key) => values.get(key), put: async (key, value) => values.set(key, value) };
}

test('the authorized endpoint exposes only the temporary access grant', async () => {
  const state = storage();
  const seed = { clientID: 'public-id', access: 'fixture-bearer', refresh: 'fixture-renewal',
    expiresAt: Date.now() + 3600_000 };
  const object = new ChatGPTSession({ storage: state }, { OPENAI_OAUTH_SEED: JSON.stringify(seed) });
  const env = { CI_ACCESS_KEY: KEY, SESSION: { idFromName: (name) => name, get: () => object } };
  assert.equal((await worker.fetch(request('wrong'), env)).status, 401);
  assert.equal((await worker.fetch(new Request(URL), env)).status, 405);
  assert.equal(await state.get('oauth'), undefined);
  const grant = await worker.fetch(request(KEY), env);
  assert.deepEqual(await grant.json(), { access_token: 'fixture-bearer' });
  assert.equal(grant.headers.get('Cache-Control'), 'no-store');
  assert.deepEqual(await state.get('oauth'), seed);
});

test('parallel jobs share one refresh and the replacement survives a restart', async (t) => {
  const state = storage({ clientID: 'public-id', access: 'old', refresh: 'old-refresh', expiresAt: 0 });
  const renew = t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, 'https://auth.openai.com/api/accounts/oauth/token');
    assert.equal(options.redirect, 'manual');
    assert.ok(options.signal instanceof AbortSignal);
    const fields = new URLSearchParams(options.body);
    assert.equal(fields.get('grant_type'), 'refresh_token');
    assert.equal(fields.get('refresh_token'), 'old-refresh');
    assert.equal(fields.get('client_id'), 'public-id');
    assert.equal(fields.get('resource'), 'https://api.openai.com/v1');
    return Response.json({ access_token: 'renewed', refresh_token: 'new-refresh', expires_in: 3600 });
  });
  const first = new ChatGPTSession({ storage: state }, {});
  const calls = await Promise.all([first.fetch(), first.fetch(), first.fetch()]);
  for (const call of calls) assert.deepEqual(await call.json(), { access_token: 'renewed' });
  const restarted = new ChatGPTSession({ storage: state }, {});
  assert.deepEqual(await (await restarted.fetch()).json(), { access_token: 'renewed' });
  assert.equal(renew.mock.callCount(), 1);
  assert.equal((await state.get('oauth')).refresh, 'new-refresh');
});

test('a temporary exchange failure preserves the current grant only while it is valid', async (t) => {
  const session = { clientID: 'public-id', access: 'current', refresh: 'current-refresh',
    expiresAt: Date.now() + 60_000 };
  const state = storage(session);
  const renew = t.mock.method(globalThis, 'fetch', async () => {
    throw new Error('private fixture detail');
  });
  const object = new ChatGPTSession({ storage: state }, {});
  const current = await object.fetch();
  assert.equal(current.headers.get('X-ChatGPT-OAuth-Status'), 'exchange_transport');
  assert.deepEqual(await current.json(), { access_token: 'current' });
  assert.deepEqual(await (await object.fetch()).json(), { access_token: 'current' });
  assert.equal(renew.mock.callCount(), 1);
  await state.put('oauth', { ...session, expiresAt: 0 });
  const expired = await object.fetch();
  assert.equal(expired.status, 503);
  assert.equal(expired.headers.get('X-ChatGPT-OAuth-Status'), 'exchange_transport');
  assert.deepEqual(await expired.json(), { error: 'chatgpt_authorization_unavailable' });
});

function budgetObject() {
  const state = storage();
  let pending = Promise.resolve();
  return new ActionsRunBudget({ storage: {
    async setAlarm() {},
    transaction(fn) {
      const next = pending.then(() => fn(state));
      pending = next.catch(() => {});
      return next;
    },
  } });
}

test('the broker accepts only a live job on the pinned workflow and shares its run budget', async (t) => {
  const rsa = { name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048,
    publicExponent: Uint8Array.from([1, 0, 1]), hash: 'SHA-256' };
  const keys = await crypto.subtle.generateKey(rsa, true, ['verify', 'sign']);
  const publicKey = await crypto.subtle.exportKey('jwk', keys.publicKey);
  const signingKey = { ...publicKey, kid: 'fixture-key', use: 'sig' };
  const repo = 'example/unbrowse-core';
  const workflow = repo + '/.github/workflows/trusted.yml@refs/heads/staging';
  const sha = 'a'.repeat(40);
  const now = Math.floor(Date.now() / 1000);
  const claims = {
    iss: 'https://token.actions.githubusercontent.com',
    aud: 'unbrowse-ci-chatgpt-access',
    iat: now - 1, nbf: now - 1, exp: now + 299,
    repository: repo, repository_id: '123', repository_owner_id: '456',
    workflow_ref: repo + '/.github/workflows/untrusted.yml@refs/pull/10/merge',
    workflow_sha: 'b'.repeat(40),
    job_workflow_ref: workflow, job_workflow_sha: sha,
    event_name: 'pull_request',
    run_id: '789', run_attempt: '1', check_run_id: '100', jti: 'entry-one',
  };
  const policy = JSON.stringify({
    repository: repo, repository_id: '123', owner_id: '456',
    workflows: [{ ref: workflow, sha, events: ['pull_request'], token_budget: 100 }],
  });
  async function signed(overrides = {}) {
    const encode = value => Buffer.from(JSON.stringify(value)).toString('base64url');
    const parts = encode({ alg: 'RS256', kid: signingKey.kid }) + '.' + encode({ ...claims, ...overrides });
    const signature = await crypto.subtle.sign(rsa, keys.privateKey, new TextEncoder().encode(parts));
    return parts + '.' + Buffer.from(signature).toString('base64url');
  }
  const exchange = (identity, tokens = 10, jobToken = 'fixture-job') => new Request(URL, {
    method: 'POST',
    headers: {
      Authorization: 'Bearer ' + identity,
      'X-GitHub-Job-Token': jobToken,
      'X-Unbrowse-Reserved-Tokens': String(tokens),
    },
  });

  let status = 'in_progress';
  let githubAttempt = 1;
  let mergedPulls = [];
  let verifiedPull = null;
  const network = t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(options.redirect, 'manual');
    if (url === claims.iss + '/.well-known/jwks') {
      assert.equal(options.headers.Authorization, undefined);
      return Response.json({ keys: [signingKey] });
    }
    assert.equal(options.headers.Authorization, 'Bearer fixture-job');
    assert.equal(options.headers['Cache-Control'], 'no-cache');
    if (url === 'https://api.github.com/repos/' + repo + '/commits/' + sha + '/pulls') return Response.json(mergedPulls);
    if (url === 'https://api.github.com/repos/' + repo + '/pulls/10') return Response.json(verifiedPull);
    assert.match(url, new RegExp('/actions/jobs/(100|101)$'));
    return Response.json({ id: Number(url.split('/').at(-1)), status, run_id: 789, run_attempt: githubAttempt });
  });
  let grants = 0;
  const budget = budgetObject();
  const env = {
    ACTIONS_BROKER_POLICY: policy,
    CI_ACCESS_KEY: KEY,
    RUN_BUDGET: { idFromName: id => id, get: id => {
      assert.equal(id, '789');
      return { fetch: (url, options) => budget.fetch(new Request(url, options)) };
    } },
    SESSION: { idFromName: id => id, get: () => ({ fetch: () => {
      grants += 1;
      return Response.json({ access_token: 'fixture-oauth' });
    } }) },
  };

  for (const invalid of [{ exp: now - 1 }, { aud: 'wrong' }, { repository_id: '1234' },
    { job_workflow_sha: 'c'.repeat(40) }, { event_name: 'push' }, { run_id: '../789' }]) {
    assert.equal((await worker.fetch(exchange(await signed(invalid)), env)).status, 401);
  }
  assert.equal((await worker.fetch(request(KEY), env)).status, 401);
  const migration = { ...env, ENABLE_LEGACY_CI_KEY: 'true' };
  const scoped = new Request(URL.replace('/chatgpt-access', '/chatgpt-actions-access'), {
    method: 'POST', headers: { Authorization: 'Bearer ' + KEY },
  });
  assert.equal((await worker.fetch(scoped, migration)).status, 401);
  assert.equal(network.mock.callCount(), 0);
  const identity = await signed();
  const [header, body, signature] = identity.split('.');
  const altered = [header, body, (signature[0] === 'a' ? 'b' : 'a') + signature.slice(1)].join('.');
  assert.equal((await worker.fetch(exchange(altered), env)).status, 401);
  assert.equal(network.mock.callCount(), 1);

  const reservation = exchange(identity, 70);
  const signedEndpoint = URL.replace('/chatgpt-access', '/chatgpt-actions-access');
  const granted = await worker.fetch(new Request(signedEndpoint, reservation), migration);
  assert.deepEqual(await granted.json(), { access_token: 'fixture-oauth' });
  assert.equal((await worker.fetch(exchange(identity, 5), env)).status, 409);
  const others = await Promise.all(['two', 'three'].map(async jti =>
    worker.fetch(exchange(await signed({ jti, check_run_id: '101' }), 20), env)));
  assert.deepEqual(others.map(r => r.status).sort(), [200, 429]);

  githubAttempt = 2;
  assert.equal((await worker.fetch(exchange(await signed({ jti: 'old-attempt' }), 1), env)).status, 401);
  assert.equal((await worker.fetch(exchange(await signed({ jti: 'over-budget', run_attempt: '2' }), 11), env)).status, 429);
  status = 'completed';
  assert.equal((await worker.fetch(exchange(await signed({ jti: 'job-ended', run_attempt: '2' }), 1), env)).status, 401);
  assert.equal(grants, 2);

  status = 'in_progress';
  let timer;
  env.SESSION.get = () => ({ fetch: () => {
    timer = t.mock.method(Date, 'now', () => (now + 300) * 1000);
    return Response.json({ access_token: 'fixture-oauth' });
  } });
  try {
    const delayed = await worker.fetch(exchange(await signed({ jti: 'ended-mid-exchange', run_attempt: '2' }), 1), env);
    assert.equal(delayed.status, 401);
    assert.deepEqual(await delayed.json(), { error: 'unauthorized' });
  } finally {
    timer?.mock.restore();
  }

  await t.test('post-merge authorization requires the exact code approved by a configured GitHub merger', async () => {
    const postMerge = {
      ...env,
      ACTIONS_BROKER_POLICY: {
        repository: repo, repository_id: '123', owner_id: '456',
        workflows: [
          { ref: workflow, merge_actors: ['42'], events: ['push', 'pull_request'], token_budget: 100 },
          { ref: repo + '/.github/workflows/trusted.yml@refs/heads/release/*',
            merge_actors: ['42'], events: ['push'], token_budget: 100 },
        ],
      },
      SESSION: { idFromName: id => id, get: () => ({ fetch: () => Response.json({ access_token: 'fixture-oauth' }) }) },
    };
    const trigger = {
      ref: 'refs/heads/staging', ref_type: 'branch', sha, event_name: 'push',
      workflow_ref: workflow, workflow_sha: sha, run_attempt: '2', jti: 'post-merge',
    };
    const post = async overrides => worker.fetch(exchange(await signed({ ...trigger, ...overrides }), 1), postMerge);
    const association = {
      number: 10, merged_at: '2026-11-26T01:00:00Z', merge_commit_sha: sha,
      base: { ref: 'staging', repo: { id: 123 } },
    };

    // GitHub signed a job on staging, but the commit got there by a direct push.
    assert.equal((await post()).status, 401);
    mergedPulls = [association];
    verifiedPull = { ...association, merged: true, merged_by: { id: 99 } };
    assert.equal((await post()).status, 401);
    verifiedPull = { ...verifiedPull, merged_by: { id: 42 }, base: { ref: 'staging', repo: { id: 999 } } };
    assert.equal((await post()).status, 401);
    verifiedPull = { ...association, merged: true, merged_by: { id: 42 } };
    for (const inconsistent of [
      { event_name: 'pull_request' },
      { ref: 'refs/heads/feature' },
      { workflow_ref: repo + '/.github/workflows/untrusted.yml@refs/heads/feature' },
      { workflow_sha: 'b'.repeat(40) },
      { sha: 'b'.repeat(40) },
    ]) {
      assert.equal((await post(inconsistent)).status, 401);
    }
    assert.equal((await post()).status, 200);
    assert.equal((await post()).status, 409);
    assert.equal((await post({
      job_workflow_ref: undefined, job_workflow_sha: undefined, jti: 'direct-post-merge',
    })).status, 200);

    const release = ref => ({
      ref, workflow_ref: repo + '/.github/workflows/release.yml@' + ref,
      job_workflow_ref: repo + '/.github/workflows/trusted.yml@' + ref, jti: 'released',
    });
    assert.equal((await post(release('refs/heads/release/14.2/untrusted'))).status, 401);
    assert.equal((await post(release('refs/heads/release/14.2'))).status, 200);
  });
});
