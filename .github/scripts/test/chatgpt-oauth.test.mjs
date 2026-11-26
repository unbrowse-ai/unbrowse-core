import assert from 'node:assert/strict';
import { test } from 'node:test';
import worker, { ChatGPTSession } from '../../ci-oauth/worker.mjs';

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
    assert.equal(options.body.get('grant_type'), 'refresh_token');
    assert.equal(options.body.get('refresh_token'), 'old-refresh');
    assert.equal(options.body.get('client_id'), 'public-id');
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
