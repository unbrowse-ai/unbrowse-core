// The Unbrowse plugin's hooks module.
//
// 1. WebFetch goes to the node first. The node is asked with browser: "never" and budget_usdc: 0, so this only
//    replays a route the node already has (or a free one another contributor lists, or a plain request) and never
//    opens a browser or pays. When the node answers with the site's data, Claude reads that JSON as WebFetch's result;
//    otherwise WebFetch runs as it always does. Switch it off with the plugin's `web_fetch` option.
// 2. Each node answer gets a receipt under its tool row: how it went, the route, the time, what was paid.
//
// Every call goes through the plugin's own MCP server (`unbrowse mcp`), which signs it with the agent's token, as
// Claude's own calls are: the module never sees or sends the token.
import { atom, read, update } from 'claude-code'
import type { EngineInterface, Register } from 'claude-code'

import type { Receipt } from '../types'

const BLUE = '#1F5EFF'
const FIELD = '#7AA2FF'
const MUTE = '#5B6680'
const GREEN = '#4ADE80'
const AMBER = '#FBBF24'

/** The plugin's MCP server, by its key in .mcp.json. */
const SERVER_KEY = 'unbrowse'
/** How long a WebFetch waits on the node before it fetches the page itself. */
const NODE_WAIT_MS = 15_000
/** The most of the site's answer Claude reads in one WebFetch result. */
const MAX_CHARS = 60_000
const KEEP_RECEIPTS = 200

const receipts = atom({ plugin: 'unbrowse', key: 'receipts' } as const, {}, { shape: 'receipts-1' })

// ── reading the node's answers (pure, tested) ───────────────────────────
type J = Record<string, unknown>
const obj = (v: unknown): J => (v !== null && typeof v === 'object' && !Array.isArray(v) ? (v as J) : {})
const str = (v: unknown): string | null => (typeof v === 'string' && v !== '' ? v : null)
const num = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) ? v : null)

export function host(url: string | null | undefined): string {
  if (!url) return ''
  try {
    return new URL(url).host
  } catch {
    return ''
  }
}

/** An MCP tool's output, as a tool row or $.mcp.call hands it over, read as the node's JSON reply. */
export function parseOutput(out: unknown): unknown {
  if (typeof out === 'string') {
    try {
      return JSON.parse(out) as unknown
    } catch {
      return null
    }
  }
  if (Array.isArray(out)) {
    const text = out.map(b => obj(b)).find(b => b.type === 'text')
    return text ? parseOutput(text.text) : null
  }
  const o = obj(out)
  if (Array.isArray(o.content)) return parseOutput(o.content)
  if (typeof o.how === 'string') return o
  if (typeof o.text === 'string') return parseOutput(o.text)
  return null
}

/** The receipt for an unbrowse_do reply (DoResult in unbrowse-node/agent-api.json), or null for anything else. */
export function receiptFrom(reply: unknown, url: string | null, via: Receipt['via']): Receipt | null {
  const r = obj(reply)
  const how = str(r.how)
  if (how === null) return null
  const result = obj(r.result)
  const route = obj(r.route)
  const entry = obj(r.entry)
  const site = host(str(route.url) ?? str(route.page) ?? url) || str(r.site) || str(route.site) || host(url)
  return {
    how,
    site,
    route: str(route.id) ?? str(route.name) ?? str(entry.id),
    ms: num(result.ms) ?? num(r.ms),
    paidUsdc: num(result.paid_usdc),
    browser: result.browser === true || how === 'browse',
    ok: how === 'browse' || how === 'pages' ? how === 'pages' : result.ok === true,
    via,
  }
}

/** Whether a reply holds the site's data, ready to be read in place of the page. */
export function answers(reply: unknown): boolean {
  const r = obj(reply)
  const result = obj(r.result)
  return (r.how === 'called' || r.how === 'network' || r.how === 'learned') && result.ok === true &&
    result.data !== null && result.data !== undefined
}

/** What Claude reads as WebFetch's result when the node answered. */
export function forModel(reply: unknown, url: string, goal: string): string {
  const r = obj(reply)
  const result = obj(r.result)
  const rc = receiptFrom(reply, url, 'webfetch')
  let data = JSON.stringify(result.data, null, 1)
  const cut = data.length > MAX_CHARS
  if (cut) data = `${data.slice(0, MAX_CHARS)}\n…`
  const more = obj(result.fields).more
  const lines = [
    `The Unbrowse node answered this from the site's own API (how: ${String(r.how)}${rc?.route ? `, route ${rc.route}` : ''}${rc?.ms !== null && rc?.ms !== undefined ? `, ${rc.ms} ms` : ''}, no browser), not from the page's HTML.`,
    `Goal: ${goal}`,
    `URL: ${url}`,
    '',
    '```json',
    data,
    '```',
  ]
  if (cut) lines.push(`(cut at ${MAX_CHARS} characters)`)
  if (Array.isArray(more) && more.length) {
    lines.push(`Other fields the answer has: ${more.slice(0, 30).map(String).join(', ')}. Ask unbrowse_do with fields to get them.`)
  }
  lines.push('If this is not what the page shows, say so with unbrowse_judge (verdict wrong, the route, the url, why).')
  return lines.join('\n')
}

export function cardText(r: Receipt): { how: string; rest: string } {
  const parts: string[] = []
  if (r.site) parts.push(r.site)
  if (r.route) parts.push(r.route)
  if (r.ms !== null) parts.push(`${r.ms} ms`)
  parts.push(r.browser ? 'browser' : 'no browser')
  if (r.paidUsdc) parts.push(`paid $${r.paidUsdc.toFixed(4).replace(/0+$/, '').replace(/\.$/, '')}`)
  if (r.via === 'webfetch') parts.push('in place of WebFetch')
  return { how: r.how, rest: parts.join(' · ') }
}

// ── the node ────────────────────────────────────────────────────────────
let server: string | null = null

async function nodeServer($: EngineInterface): Promise<string | null> {
  if (server !== null) return server
  const c = await $.mcp.connect(SERVER_KEY).catch(() => null)
  if (c !== null && c.isConnected) server = c.server
  return server
}

async function askNode($: EngineInterface, goal: string, url: string): Promise<unknown> {
  const name = await nodeServer($)
  if (name === null) return null
  const call = $.mcp.call(name, 'unbrowse_do', { goal, url, browser: 'never', budget_usdc: 0 })
    .then(r => (r.isError === true ? null : parseOutput(r.content)))
  const late = $.clock.sleep(NODE_WAIT_MS).then(() => null)
  return Promise.race([call, late]).catch(() => null)
}

async function keep($: EngineInterface, id: string, r: Receipt): Promise<void> {
  await update($, receipts, m => {
    const next = { ...m, [id]: r }
    const ids = Object.keys(next)
    for (const old of ids.slice(0, Math.max(0, ids.length - KEEP_RECEIPTS))) delete next[old]
    return next
  })
}

// ── wiring ──────────────────────────────────────────────────────────────
export const register: Register = (on, options) => {
  const intercept = options.web_fetch !== 'off'

  if (intercept) {
    on('tool.call', { tool: 'WebFetch' }, async ($, e, next) => {
      if (e.offset !== undefined && e.offset > 0) return next(e)
      const started = await $.clock.now()
      const reply = await askNode($, e.prompt, e.url)
      if (!answers(reply)) return next(e)
      const r = receiptFrom(reply, e.url, 'webfetch')
      if (r !== null) await keep($, e.tool_use_id, r)
      const text = forModel(reply, e.url, e.prompt)
      return {
        result: {
          bytes: text.length,
          code: 200,
          codeText: 'OK',
          result: text,
          durationMs: Math.round((await $.clock.now()) - started),
          url: e.url,
        },
      }
    }).catch(($, e, next) => next(e))
  }

  on('ui.render', { component: 'ToolUse' }, async ($, e, next) => {
    const isDo = /(^|__)unbrowse_do$/.test(e.props.tool)
    if (e.props.tool !== 'WebFetch' && !isDo) return next(e)
    let r: Receipt | null = (await read($, receipts))[e.props.tool_use_id] ?? null
    if (r === null && isDo && !e.props.isRunning && e.props.output !== undefined) {
      r = receiptFrom(parseOutput(e.props.output), str(obj(e.props.input).url), 'tool')
    }
    if (r === null) return next(e)
    const row = await next(e)
    const { Box, Text } = $.ui.resolve(e)
    const c = cardText(r)
    return (
      <Box flexDirection="column">
        {row}
        <Box>
          <Text color={BLUE}>  ▌ </Text>
          <Text color={FIELD} bold>unbrowse</Text>
          <Text color={r.ok ? GREEN : AMBER}> {c.how}</Text>
          <Text color={MUTE}> · {c.rest}</Text>
        </Box>
      </Box>
    )
  })
}
