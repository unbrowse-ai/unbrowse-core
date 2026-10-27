---
name: unbrowse-node
description: Use websites through the Unbrowse node on this machine instead of a browser. Search the node's routes for what you need, have it learn a new route from a page when none fits (its browser walks the page once and keeps the call that answers your goal), then call the route for the site's JSON. Use whenever a task needs data from, or an action on, a website.
---

# unbrowse-node

The Unbrowse app runs a node on this machine. A **route** is a website's own API call, learned once and replayed
without a browser. You drive it; the owner only watches, approves big payments and handles the money.

## Connect (once)

The owner makes your key in the app (Wallet, New agent key) and gives you its setup:

```sh
claude mcp add --transport http unbrowse http://127.0.0.1:7788/mcp --header "Authorization: Bearer <token>"
# or, for the CLI and HTTP:
export UNBROWSE_NODE=http://127.0.0.1:7788 UNBROWSE_AGENT_TOKEN=<token>
```

## Work

1. **Search first.** `unbrowse_search` with what you want ("hn stories", "carousell listings"). A route that fits
   is the fastest path: tens to hundreds of milliseconds, no browser.
2. **Learn when nothing fits.** `unbrowse_learn` with a `url` of a page that shows the data and a `goal` in plain
   words. Put the thing you'd search for in the URL's query (`https://hn.algolia.com/?q=rust`): that value becomes
   the route's input. The node's browser walks the page, picks the request that answers the goal and keeps it.
3. **Call.** `unbrowse_call` with the `route_id` and `inputs` (by name, from the route's `inputs`). You get the
   site's JSON back. Reuse the route for every later call with new inputs.

If a call spends money on the site, pass `pays_usd`: above your key's threshold it waits for the owner (up to five
minutes; no answer declines). A listed route costs its detail fee in UNB, charged only if the call passes.

## CLI

```sh
unb search hn stories
unb learn "https://hn.algolia.com/?q=rust" search Hacker News stories
unb call <route id> q=tauri
```

## TypeScript and Python

`@unbrowse/node` and `unbrowse-node` (in `unbrowse-sdk/`) wrap the same API: `search`, `learn`, `call`, and
`browser()` for driving pages by hand. Both read `UNBROWSE_NODE` and `UNBROWSE_AGENT_TOKEN`.

```ts
const node = new UnbrowseNode();
const [route] = await node.search("hn stories");
const res = await node.call(route.id, { q: "tauri" }); // read res.retry before running a failed write again
```

## When it fails

- `the node is paused by its owner`: wait, or ask the owner.
- A call that fails is never charged. Try `unbrowse_learn` again on the page: a site that changed is relearned.
- `this agent key isn't authorised to pay`: the route is listed (paid) and your key has no cap on the chain yet;
  ask the owner.
