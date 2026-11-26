import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { githubActionsGrant } from '../ci-oauth/actions-grant.mjs';

// Only the merge provenance queries use live GitHub data. The issuer, active job,
// and policy are fixtures, so this check cannot admit an actual OAuth request.
const repository = process.env.GITHUB_REPOSITORY;
const trustedSha = '4b71ca5b9d672d71b3876180adfdab4f9af27ce8';
const ref = 'refs/heads/staging';
const workflow = repository + '/.github/workflows/qa.yml@' + ref;
const issuer = 'https://token.actions.githubusercontent.com';
const api = 'https://api.github.com/repos/' + repository;
const now = Math.floor(Date.now() / 1000);

const key = await crypto.subtle.generateKey(
  { name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' },
  true, ['sign', 'verify'],
);
const publicKey = { ...await crypto.subtle.exportKey('jwk', key.publicKey), kid: 'merge-probe', use: 'sig' };
const network = globalThis.fetch;
globalThis.fetch = (url, options) => {
  if (url === issuer + '/.well-known/jwks') return Promise.resolve(Response.json({ keys: [publicKey] }));
  if (url === api + '/actions/jobs/103') {
    return Promise.resolve(Response.json({ id: 103, run_id: 101, run_attempt: 1, status: 'in_progress' }));
  }
  assert.ok(url.startsWith(api + '/commits/') || url.startsWith(api + '/pulls/'));
  assert.equal(options.redirect, 'manual');
  return network(url, options);
};

async function grant(sha, merger) {
  const claims = {
    iss: issuer, aud: 'unbrowse-ci-chatgpt-access', iat: now - 1, nbf: now - 1, exp: now + 120,
    ref, ref_type: 'branch', sha, workflow_ref: workflow, workflow_sha: sha, event_name: 'push',
    repository, repository_id: process.env.GITHUB_REPOSITORY_ID, repository_owner_id: process.env.GITHUB_REPOSITORY_OWNER_ID,
    run_id: '101', run_attempt: '1', check_run_id: '103', jti: 'fixture-proof',
  };
  const encode = object => Buffer.from(JSON.stringify(object)).toString('base64url');
  const unsigned = encode({ alg: 'RS256', kid: publicKey.kid }) + '.' + encode(claims);
  const signature = await crypto.subtle.sign(key.privateKey.algorithm.name, key.privateKey, Buffer.from(unsigned));
  return githubActionsGrant(new Headers({
    Authorization: 'Bearer ' + unsigned + '.' + Buffer.from(signature).toString('base64url'),
    'X-GitHub-Job-Token': process.env.PROOF_GITHUB_TOKEN,
    'X-Unbrowse-Reserved-Tokens': '1',
  }), {
    repository, repository_id: claims.repository_id, owner_id: claims.repository_owner_id,
    workflows: [{ ref: workflow, events: ['push'], merge_actors: [merger], token_budget: 100 }],
  });
}

assert.equal((await grant(trustedSha, '3887946'))?.tokens, 1, 'GitHub must confirm the trusted squash merge');
assert.equal(await grant(trustedSha, '1'), null, 'a merger outside the policy must be refused');
assert.equal(await grant(process.env.GITHUB_SHA, '3887946'), null, 'a branch-only commit must be refused');
console.log('GITHUB_MERGE_PROVENANCE_OK trusted squash merge admitted; wrong merger and unmerged commit refused');
execFileSync('python3', ['-E', '.github/qa/probe-pr-skill-inputs.py'], { stdio: 'inherit' });
