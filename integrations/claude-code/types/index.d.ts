/** What one node answer did, as the card under its tool row says it. */
export type Receipt = {
  /** called | network | learned | browse | pages */
  how: string
  /** The site's host, e.g. news.ycombinator.com */
  site: string
  /** The route's id or name; for a network route, its entry id */
  route: string | null
  /** The call's own time, as the node measured it */
  ms: number | null
  /** USDC paid for another contributor's route; null or 0 when nothing was paid */
  paidUsdc: number | null
  /** Whether the node's browser was used */
  browser: boolean
  ok: boolean
  /** webfetch: a WebFetch the plugin answered from the node; tool: Claude's own unbrowse_do */
  via: 'webfetch' | 'tool'
}

declare module 'claude-code' {
  interface PluginState {
    unbrowse: { receipts: Shaped<Record<string, Receipt>> }
  }
}
