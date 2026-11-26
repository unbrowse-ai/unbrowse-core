// Issue short-lived OpenCode access grants to GitHub Actions. Only this storage object holds the renewable session.
const TOKEN_URL = 'https://auth.openai.com/api/accounts/oauth/token';
const PATH = '/v1/chatgpt-access';
const MIN_LIFETIME = 20 * 60 * 1000;
const encoder = new TextEncoder();

function reply(body, status = 200) {
  return Response.json(body, { status, headers: { 'Cache-Control': 'no-store' } });
}

async function matches(supplied, expected) {
  if (!expected || !supplied) return false;
  const [left, right] = await Promise.all([supplied, `Bearer ${expected}`].map(async (value) =>
    new Uint8Array(await crypto.subtle.digest('SHA-256', encoder.encode(value)))));
  return left.reduce((difference, byte, index) => difference | (byte ^ right[index]), 0) === 0;
}

export default {
  async fetch(request, env) {
    if (new URL(request.url).pathname !== PATH) return reply({ error: 'not_found' }, 404);
    if (request.method !== 'POST') return reply({ error: 'method_not_allowed' }, 405);
    if (!await matches(request.headers.get('Authorization'), env.CI_ACCESS_KEY)) {
      return reply({ error: 'unauthorized' }, 401);
    }
    return env.SESSION.get(env.SESSION.idFromName('unbrowse-ci')).fetch(`https://oauth-state.invalid${PATH}`, {
      method: 'POST',
    });
  },
};

export class ChatGPTSession {
  constructor(ctx, env) {
    this.storage = ctx.storage;
    this.seed = env.OPENAI_OAUTH_SEED;
    this.pending = null;
  }

  async fetch() {
    // All concurrent callers share one exchange for this rotating OAuth session.
    this.pending ??= this.access().finally(() => { this.pending = null; });
    try {
      const accessToken = await this.pending;
      return reply({ access_token: accessToken });
    } catch {
      return reply({ error: 'chatgpt_authorization_unavailable' }, 503);
    }
  }

  async access() {
    let session = await this.storage.get('oauth');
    if (this.seed) {
      const seed = JSON.parse(this.seed);
      if (!session || (seed.generation && seed.generation !== session.generation)) {
        session = seed;
        await this.storage.put('oauth', session);
      }
    }
    if (!session?.access || !session.refresh || !session.clientID) throw new Error('missing OAuth seed');
    if (session.expiresAt - Date.now() >= MIN_LIFETIME) return session.access;

    const response = await fetch(TOKEN_URL, {
      method: 'POST',
      redirect: 'error',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
      body: new URLSearchParams({
        grant_type: 'refresh_token',
        client_id: session.clientID,
        refresh_token: session.refresh,
        resource: 'https://api.openai.com/v1',
      }),
      signal: AbortSignal.timeout(15000),
    });
    if (!response.ok) throw new Error('OAuth renewal failed');
    const next = await response.json();
    if (!next.access_token || !next.refresh_token || !Number.isFinite(next.expires_in)) {
      throw new Error('incomplete OAuth renewal');
    }
    session = { ...session, access: next.access_token, refresh: next.refresh_token,
      expiresAt: Date.now() + next.expires_in * 1000 };
    await this.storage.put('oauth', session);
    return session.access;
  }
}
