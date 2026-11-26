const ISSUER = 'https://token.actions.githubusercontent.com';
const AUDIENCE = 'unbrowse-ci-chatgpt-access';
const JWKS = ISSUER + '/.well-known/jwks';
const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: true });
const rsa = { name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' };
const identifier = /^[1-9][0-9]{0,19}$/;
const compact = /^[A-Za-z0-9_-]+$/;
const commit = /^[a-f0-9]{40}$/;
const branchRef = /^refs\/heads\/(main|staging|release\/[0-9]+\.[0-9]+)$/;
const branchEvents = new Set(['push', 'schedule', 'workflow_dispatch', 'workflow_run']);

let keySet;

function decode(segment) {
  if (!compact.test(segment)) throw new Error('Bad JWT encoding');
  return Uint8Array.from(atob(segment.replace(/-/g, '+').replace(/_/g, '/')), char => char.charCodeAt(0));
}

async function readGitHub(url, headers = {}) {
  const abort = new AbortController();
  const timeout = setTimeout(() => abort.abort(), 10_000);
  try {
    const reply = await fetch(url, {
      headers: { 'User-Agent': 'Unbrowse CI OAuth', ...headers },
      redirect: 'manual',
      signal: abort.signal,
    });
    return reply.ok ? await reply.json() : null;
  } finally {
    clearTimeout(timeout);
  }
}

async function signingKey(kid) {
  if (!keySet || keySet.expires <= Date.now()) {
    keySet = { expires: Date.now() + 300_000, pending: readGitHub(JWKS) };
    // Share the fetch across requests without retaining an upstream failure for the cache interval.
    const current = keySet;
    current.pending.then(
      body => { if (!Array.isArray(body?.keys) && keySet === current) keySet = undefined; },
      () => { if (keySet === current) keySet = undefined; },
    );
  }
  const jwks = await keySet.pending;
  const jwk = jwks?.keys?.find(value =>
    value.kid === kid && value.kty === 'RSA' && value.alg === 'RS256' && value.use === 'sig');
  return jwk && await crypto.subtle.importKey('jwk', jwk, rsa, false, ['verify']);
}

function workflowPolicy(claims, policy) {
  if (!policy || !/^[A-Za-z0-9_-][A-Za-z0-9_.-]*\/[A-Za-z0-9_-][A-Za-z0-9_.-]*$/.test(policy.repository) ||
      !identifier.test(policy.repository_id) || !identifier.test(policy.owner_id) ||
      claims.repository !== policy.repository || claims.repository_id !== policy.repository_id ||
      claims.repository_owner_id !== policy.owner_id || !Array.isArray(policy.workflows)) return null;

  // A caller ref may describe PR code. For reusable workflows require the identity of the called workflow.
  const reusable = Object.hasOwn(claims, 'job_workflow_ref') || Object.hasOwn(claims, 'job_workflow_sha');
  const ref = reusable ? claims.job_workflow_ref : claims.workflow_ref;
  const sha = reusable ? claims.job_workflow_sha : claims.workflow_sha;
  if (typeof ref !== 'string' || !commit.test(sha)) return null;
  const listens = rule => Array.isArray(rule.events) && rule.events.includes(claims.event_name);
  const pinned = policy.workflows.find(rule => ref === rule.ref && sha === rule.sha && listens(rule));
  if (pinned) return { rule: pinned };

  // A configured post-merge rule follows the branch's accepted merges, not arbitrary code pushed to its ref.
  const branch = branchRef.exec(claims.ref)?.[1];
  if (!branch || claims.ref_type !== 'branch' || !branchEvents.has(claims.event_name) ||
      claims.sha !== sha || claims.workflow_sha !== sha) return null;
  const fromRepositoryBranch = value => typeof value === 'string' &&
    value.startsWith(policy.repository + '/.github/workflows/') && value.endsWith('@' + claims.ref);
  if (!fromRepositoryBranch(ref) || !fromRepositoryBranch(claims.workflow_ref)) return null;
  const release = branch.startsWith('release/');
  const releasePattern = release ? ref.slice(0, -claims.ref.length) + 'refs/heads/release/*' : null;
  const merged = policy.workflows.find(rule => (rule.ref === ref || (release && rule.ref === releasePattern)) &&
    listens(rule) && !Object.hasOwn(rule, 'sha') &&
    Array.isArray(rule.merge_actors) && rule.merge_actors.length > 0 &&
    rule.merge_actors.every(actor => typeof actor === 'string' && identifier.test(actor)));
  return merged ? { rule: merged, mergeBases: release ? [branch, 'staging'] : [branch], sha } : null;
}

async function approvedMerge(api, headers, repositoryId, bases, sha, actors) {
  const tracked = pull => pull.merge_commit_sha === sha && bases.includes(pull.base?.ref) &&
    String(pull.base?.repo?.id) === repositoryId;
  const associated = await readGitHub(api + '/commits/' + sha + '/pulls', headers);
  if (!Array.isArray(associated)) return false;
  const candidate = associated.find(pull => pull.merged_at && tracked(pull) && identifier.test(pull.number));
  if (!candidate) return false;
  const pull = await readGitHub(api + '/pulls/' + candidate.number, headers);
  return pull?.merged === true && pull.number === candidate.number && tracked(pull) &&
    actors.includes(String(pull.merged_by?.id));
}

export async function githubActionsGrant(headers, configuredPolicy) {
  const auth = headers.get('Authorization') ?? '';
  const jobToken = headers.get('X-GitHub-Job-Token');
  const requested = headers.get('X-Unbrowse-Reserved-Tokens') ?? '';
  if (!auth.startsWith('Bearer ') || auth.length > 16_384 || !jobToken || !identifier.test(requested)) return null;
  const tokens = Number(requested);
  if (!Number.isSafeInteger(tokens)) return null;

  try {
    const policy = typeof configuredPolicy === 'string' ? JSON.parse(configuredPolicy) : configuredPolicy;
    const segments = auth.slice(7).split('.');
    if (segments.length !== 3) return null;
    const [header, body, signature] = segments;
    const jwt = JSON.parse(decoder.decode(decode(header)));
    const claims = JSON.parse(decoder.decode(decode(body)));
    const now = Math.floor(Date.now() / 1000);
    if (jwt.alg !== 'RS256' || typeof jwt.kid !== 'string' || !compact.test(jwt.kid) || jwt.kid.length > 128 ||
        claims.iss !== ISSUER || claims.aud !== AUDIENCE ||
        ![claims.iat, claims.nbf, claims.exp].every(Number.isSafeInteger) ||
        claims.iat > now || claims.nbf > now || claims.exp <= now ||
        claims.exp <= claims.iat || claims.exp - claims.iat > 600 ||
        !identifier.test(claims.run_id) || !identifier.test(claims.run_attempt) || !identifier.test(claims.check_run_id) ||
        typeof claims.jti !== 'string' || !compact.test(claims.jti) || claims.jti.length > 128) return null;
    const source = workflowPolicy(claims, policy);
    if (!Number.isSafeInteger(source?.rule.token_budget) || tokens > source.rule.token_budget) return null;

    const key = await signingKey(jwt.kid);
    if (!key || !await crypto.subtle.verify(rsa, key, decode(signature), encoder.encode(header + '.' + body))) return null;

    // GitHub revokes the job token when the job ends. The signed ID token alone can outlive its job.
    const api = 'https://api.github.com/repos/' + policy.repository;
    const github = {
      Authorization: 'Bearer ' + jobToken,
      Accept: 'application/vnd.github+json',
      'Cache-Control': 'no-cache',
      'X-GitHub-Api-Version': '2022-11-28',
    };
    const job = await readGitHub(api + '/actions/jobs/' + claims.check_run_id, github);
    if (job?.status !== 'in_progress' || String(job.id) !== claims.check_run_id ||
        String(job.run_id) !== claims.run_id || String(job.run_attempt) !== claims.run_attempt ||
        claims.exp * 1000 <= Date.now()) return null;
    if (source.mergeBases && !await approvedMerge(api, github, policy.repository_id, source.mergeBases, source.sha,
                                                  source.rule.merge_actors)) return null;
    if (claims.exp * 1000 <= Date.now()) return null;
    return { runId: claims.run_id, nonce: claims.jti, tokens, budget: source.rule.token_budget, expires: claims.exp * 1000 };
  } catch {
    return null;
  }
}
