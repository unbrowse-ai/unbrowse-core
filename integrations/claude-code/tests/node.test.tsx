import { expect, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { answers, cardText, forModel, parseOutput, receiptFrom } from '../hooks/register'

// DoResult shapes from unbrowse-node/agent-api.json; the site is a fixture.
const CALLED = {
  how: 'called',
  route: { id: 'hn-search', url: 'https://hn.algolia.com/api/v1/search' },
  result: { ok: true, ms: 84, data: { hits: [{ title: 'Rust 2.0' }] }, error: null, paid_usdc: null, browser: false, fields: { more: ['hits[].points'] } },
}
const NETWORK = { how: 'network', entry: { id: 'net-7' }, result: { ok: true, ms: 120, data: [1], error: null, paid_usdc: 0.002, browser: false } }
const BROWSE = { how: 'browse', site: 'example.com', page: '…', why: 'needs a click', next: 'unbrowse_browse' }
const FAILED = { how: 'called', route: { id: 'r' }, result: { ok: false, ms: 50, data: null, error: 'gone', paid_usdc: null } }
const mcpText = (v: unknown) => ({ content: [{ type: 'text', text: JSON.stringify(v) }], isError: false })

test('reads replies the way the node sends them', () => {
  expect(parseOutput(mcpText(CALLED))).toEqual(CALLED)
  expect(parseOutput(mcpText(CALLED).content)).toEqual(CALLED)
  expect(parseOutput(JSON.stringify(BROWSE))).toEqual(BROWSE)
  expect(parseOutput('not json')).toBe(null)
})

test('a reply holding the data answers; a page that needs hands or a failed call does not', () => {
  expect(answers(CALLED)).toBe(true)
  expect(answers(NETWORK)).toBe(true)
  expect(answers(BROWSE)).toBe(false)
  expect(answers(FAILED)).toBe(false)
  expect(answers(null)).toBe(false)
})

test('the receipt says how, where, how long and what was paid', () => {
  const r = receiptFrom(CALLED, 'https://hn.algolia.com/?q=rust', 'webfetch')
  expect(r).toEqual({ how: 'called', site: 'hn.algolia.com', route: 'hn-search', ms: 84, paidUsdc: null, browser: false, ok: true, via: 'webfetch' })
  expect(cardText(r!).rest).toBe('hn.algolia.com · hn-search · 84 ms · no browser · in place of WebFetch')
  const n = receiptFrom(NETWORK, 'https://example.com/x', 'tool')
  expect(cardText(n!).rest).toBe('example.com · net-7 · 120 ms · no browser · paid $0.002')
  expect(receiptFrom(BROWSE, null, 'tool')?.browser).toBe(true)
  expect(receiptFrom({ nope: 1 }, null, 'tool')).toBe(null)
})

test('Claude reads the site JSON, the route and where to go next', () => {
  const text = forModel(CALLED, 'https://hn.algolia.com/?q=rust', 'find Rust stories')
  expect(text).toContain('route hn-search, 84 ms, no browser')
  expect(text).toContain('"title": "Rust 2.0"')
  expect(text).toContain('hits[].points')
  expect(text).toContain('unbrowse_judge')
})

const FETCH = { tool: 'WebFetch', url: 'https://hn.algolia.com/?q=rust', prompt: 'find Rust stories' } as const
const ENGINE = { result: { bytes: 1, code: 200, codeText: 'OK', result: 'engine fetched the page', durationMs: 900, url: FETCH.url } }

function node(on: On, reply: unknown) {
  const asked: unknown[] = []
  on('mcp.connect', () => ({ value: { isConnected: true, server: 'plugin:unbrowse:unbrowse' } }))
  on('mcp.call', (_, e) => {
    asked.push(e)
    return { value: mcpText(reply) }
  })
  on('clock.now', () => ({ value: 1_000 }))
  on('clock.sleep', () => new Promise(() => undefined))
  on('tool.call', () => ENGINE)
  return asked
}

test('WebFetch is answered from a route the node has, with no browser and nothing paid', async ($, on) => {
  const asked = node(on, CALLED)
  const out = await $.tool.call(FETCH)
  expect(JSON.stringify(out)).toContain('Rust 2.0')
  expect(JSON.stringify(out)).not.toContain('engine fetched the page')
  expect(JSON.stringify(asked)).toContain('"browser":"never"')
  expect(JSON.stringify(asked)).toContain('"budget_usdc":0')
})

test('WebFetch runs as usual when the node has no route', async ($, on) => {
  node(on, BROWSE)
  expect(JSON.stringify(await $.tool.call(FETCH))).toContain('engine fetched the page')
})

test('web_fetch off leaves WebFetch alone', { options: { web_fetch: 'off' } }, async ($, on) => {
  const asked = node(on, CALLED)
  expect(JSON.stringify(await $.tool.call(FETCH))).toContain('engine fetched the page')
  expect(asked.length).toBe(0)
})

test('a receipt card sits under Claude\'s own unbrowse_do call', async ($, on) => {
  on('ui.render', ($, e) => {
    const { Text } = $.ui.resolve(e)
    return <Text>row</Text>
  })
  for (const surface of ['terminal', 'desktop'] as const) {
    const ui = await $.ui.mount({
      plugin: 'unbrowse', component: 'ToolUse', surface,
      props: {
        tool_use_id: 't1', tool: 'mcp__plugin_unbrowse_unbrowse__unbrowse_do', input: { goal: 'g', url: 'https://example.com/?q=1' },
        isRunning: false, isErrored: false, isInterrupted: false, output: mcpText(NETWORK).content,
      },
    } as never)
    const all = (await ui.findAll({ type: 'Text' })).map(t => t.text).join(' ')
    expect(all).toContain('unbrowse')
    expect(all).toContain('network')
    expect(all).toContain('paid $0.002')
    await ui.unmount()
  }
})
