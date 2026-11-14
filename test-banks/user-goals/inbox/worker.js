// The test inbox: mail for the accounts the user-goal agents make (ug-<site>@<domain>), kept for a week and shown on
// a plain page behind one password. The password is a login in the test node's vault, so an agent reads its
// confirmation mail through Unbrowse as it reads any site. Nothing of a person's is ever sent here: mail to any other
// address is refused.
import PostalMime from 'postal-mime';

const WEEK = 7 * 24 * 3600;
const esc = (s) => String(s ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
const page = (title, body, status = 200) =>
  new Response(`<!doctype html><html lang="en"><meta charset="utf-8"><title>${esc(title)}</title><body><h1>${esc(title)}</h1>${body}</body></html>`, {
    status,
    headers: { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store', 'x-robots-tag': 'noindex' },
  });

async function token(env) {
  const key = await crypto.subtle.importKey('raw', new TextEncoder().encode(env.INBOX_PASSWORD), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const sig = await crypto.subtle.sign('HMAC', key, new TextEncoder().encode('test-inbox-session'));
  return [...new Uint8Array(sig)].map((b) => b.toString(16).padStart(2, '0')).join('');
}

const loginForm = (said = '') =>
  page('Test inbox: sign in', `${said ? `<p role="alert">${esc(said)}</p>` : ''}<form method="post" action="/login">
<p><label>Username <input name="username" autocomplete="username" required></label></p>
<p><label>Password <input name="password" type="password" autocomplete="current-password" required></label></p>
<p><button type="submit">Sign in</button></p></form>`, said ? 401 : 200);

export default {
  async email(message, env) {
    const to = message.to.toLowerCase();
    if (!to.startsWith('ug-')) return message.setReject('No such address');
    if (message.rawSize > 1024 * 1024) return message.setReject('Too large');
    const mail = await PostalMime.parse(message.raw);
    const html = mail.html || '';
    const links = [...new Set([...(mail.text || '').matchAll(/https?:\/\/[^\s<>")\]]+/g), ...html.matchAll(/href="(https?:\/\/[^"]+)"/g)].map((m) => (m[1] || m[0]).replace(/&amp;/g, '&')))].slice(0, 40);
    const text = (mail.text || html.replace(/<style[\s\S]*?<\/style>/gi, '').replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ')).slice(0, 20000);
    const at = Date.now();
    const id = `${String(1e13 - at).padStart(13, '0')}-${crypto.randomUUID().slice(0, 8)}`; // newest first when listed
    await env.INBOX.put(`m:${id}`, JSON.stringify({ to, from: mail.from?.address || message.from, subject: mail.subject || '(no subject)', at, text, links }), {
      expirationTtl: WEEK,
      metadata: { to, from: mail.from?.address || message.from, subject: (mail.subject || '(no subject)').slice(0, 200), at },
    });
  },

  async fetch(request, env) {
    const url = new URL(request.url);
    const want = await token(env);
    if (url.pathname === '/login' && request.method === 'POST') {
      const form = await request.formData();
      if (form.get('password') !== env.INBOX_PASSWORD) return loginForm('That password is wrong.');
      return new Response(null, { status: 303, headers: { location: '/', 'set-cookie': `s=${want}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=86400` } });
    }
    if (!(request.headers.get('cookie') || '').split(/;\s*/).includes(`s=${want}`)) return url.pathname === '/' || url.pathname === '/login' ? loginForm() : Response.redirect(`${url.origin}/`, 303);
    if (url.pathname === '/') {
      const only = (url.searchParams.get('to') || '').toLowerCase();
      const { keys } = await env.INBOX.list({ prefix: 'm:', limit: 200 });
      const rows = keys.filter((k) => !only || k.metadata?.to === only).map((k) => `<tr><td>${esc(new Date(k.metadata?.at).toISOString())}</td><td>${esc(k.metadata?.to)}</td><td>${esc(k.metadata?.from)}</td><td><a href="/m/${esc(k.name.slice(2))}">${esc(k.metadata?.subject)}</a></td></tr>`);
      return page('Test inbox', `<form method="get" action="/"><label>Sent to <input name="to" value="${esc(only)}" placeholder="ug-site@…"></label> <button type="submit">Show</button></form>
<p>${rows.length} message${rows.length === 1 ? '' : 's'}${only ? ` to ${esc(only)}` : ''}, newest first. Messages are kept for a week.</p>
<table><thead><tr><th>Received (UTC)</th><th>To</th><th>From</th><th>Subject</th></tr></thead><tbody>${rows.join('')}</tbody></table>`);
    }
    const m = url.pathname.match(/^\/m\/([\w-]+)$/);
    const mail = m && (await env.INBOX.get(`m:${m[1]}`, 'json'));
    if (!mail) return page('No such message', '<p><a href="/">Back to the inbox</a></p>', 404);
    return page(mail.subject, `<p><a href="/">Back to the inbox</a></p><dl><dt>To</dt><dd>${esc(mail.to)}</dd><dt>From</dt><dd>${esc(mail.from)}</dd><dt>Received (UTC)</dt><dd>${esc(new Date(mail.at).toISOString())}</dd></dl>
<h2>Message</h2><pre style="white-space:pre-wrap">${esc(mail.text)}</pre><h2>Links in this message</h2><ul>${mail.links.map((l) => `<li><a href="${esc(l)}" rel="noreferrer">${esc(l)}</a></li>`).join('')}</ul>`);
  },
};
