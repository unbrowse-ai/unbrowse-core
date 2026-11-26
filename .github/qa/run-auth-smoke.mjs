import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import worker, { ActionsRunBudget } from '../ci-oauth/worker.mjs';

const environment = process.env;
const calledRef = environment.GITHUB_REPOSITORY + '/' + environment.TRUSTED_WORKFLOW_PATH + '@' + environment.GITHUB_REF;
const records = new Map();
const state = {
  get: key => records.get(key),
  put: (key, value) => records.set(key, value),
};
const budget = new ActionsRunBudget({ storage: {
  transaction: read => read(state),
  setAlarm() {},
} });
let issues = 0;
const fixture = {
  CI_ACCESS_KEY: 'fixture-legacy-key',
  ACTIONS_BROKER_POLICY: {
    repository: environment.GITHUB_REPOSITORY,
    repository_id: environment.GITHUB_REPOSITORY_ID,
    owner_id: environment.GITHUB_REPOSITORY_OWNER_ID,
    workflows: [{
      ref: calledRef,
      sha: environment.GITHUB_SHA,
      events: ['workflow_dispatch'],
      token_budget: 100,
    }],
  },
  RUN_BUDGET: {
    idFromName: name => name,
    get: id => {
      assert.equal(id, environment.GITHUB_RUN_ID);
      return { fetch: (url, options) => budget.fetch(new Request(url, options)) };
    },
  },
  SESSION: { idFromName: name => name, get: () => ({ fetch: () => {
    issues += 1;
    return Response.json({ access_token: 'synthetic-provider-access' });
  } }) },
};

function mintIdentity() {
  return execFileSync('python3', ['-I', '-c', [
    'import os, runpy',
    'fetch = runpy.run_path(".github/scripts/agent_cli.py")["fetch_actions_identity"]',
    'print(fetch(os.environ["ACTIONS_ID_TOKEN_REQUEST_URL"], os.environ["ACTIONS_ID_TOKEN_REQUEST_TOKEN"]))',
  ].join('\n')], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] }).trim();
}

const exchange = (identity, tokens) => worker.fetch(new Request('https://fixture.invalid/v1/chatgpt-access', {
  method: 'POST',
  headers: {
    Authorization: 'Bearer ' + identity,
    'X-GitHub-Job-Token': environment.OPENCODE_CHATGPT_GITHUB_JOB_TOKEN,
    'X-Unbrowse-Reserved-Tokens': String(tokens),
  },
}), fixture);

assert.equal((await exchange('fixture-legacy-key', 60)).status, 401);
const first = mintIdentity();
const admittedWorkflow = fixture.ACTIONS_BROKER_POLICY.workflows[0];
admittedWorkflow.ref = environment.GITHUB_WORKFLOW_REF;
assert.equal((await exchange(first, 60)).status, 401, 'a trusted caller cannot replace the called workflow pin');
admittedWorkflow.ref = calledRef;
const granted = await exchange(first, 60);
assert.equal(granted.status, 200, 'the real GitHub assertion and job must be valid');
assert.deepEqual(await granted.json(), { access_token: 'synthetic-provider-access' });
assert.equal((await exchange(first, 1)).status, 409);
assert.equal((await exchange(mintIdentity(), 41)).status, 429);
assert.equal(issues, 1);
console.log('RUN_AUTH_OK live reusable job authenticated; caller substitution, replay and run-budget excess refused');
