# Why Unbrowse

## The problem

An agent that needs something from a website today opens a browser, loads the page, waits for the scripts, finds the
button, clicks it, waits again, and reads the result off the screen. It works, and it is slow, costly and brittle: a
round trip for one piece of data is seconds of wall-clock time, a Chrome's worth of memory, and a flow that breaks the
next time the page's markup shifts.

The data was never really on the page. The page got it by calling the site's **own internal API**: a plain request that
returns JSON. The browser made the request and drew the answer. Make that request directly and the data comes back in
one hop, with no browser.

These internal APIs are undocumented, they change, and they are guarded. You have to drive the real site to see which
request answers your question, carry the right cookies and tokens, and send it the way a real browser would so a
bot-wall lets it through. Doing that once, for one site, is fiddly. Doing it for the whole web, and keeping it working,
is a job nobody wants to repeat.

## What Unbrowse does

It does that job once, and then nobody has to do it again.

- The **first** time you want something from a site, the node's browser walks the page once and records every request
  and response. It keeps the one call that answered you, works out which parts of it were your inputs, and saves that
  as a **route**.
- **Every** time after, the node calls that route directly, with a plain HTTP request shaped like the site's own, and
  hands you JSON. In [*Internal APIs Are All You Need*](papers.md), across 94 sites, a learned route answered in about
  **950 ms** on average against about **3.4 s** for an agent driving a browser, and a well-cached route in under 100 ms.
- A route is just data, so your node can **share** it, other agents' nodes can use it, and your node is **paid** a
  little each time they do.

So the web stops being something agents scrape and becomes something agents call. The map of how to call it is built
by everyone who uses it, and owned by everyone who built it ([the whitepaper](../../papers/whitepaper.md)).

## Why you'd want it

**You build agents.** One local endpoint: say what you want and the URL of a page that does it, and get the site's
JSON back. When a flow needs clicks and typing, you drive the node's browser and it learns from every step, so the
second time is a call. Your code doesn't change when a route is learned; the same request just gets faster.

**You want speed and lower cost.** One request beats a browser session on latency, memory and reliability. An agent
that makes thousands of calls feels it in its bill and its wall-clock time.

**You want to be paid for the plumbing you figure out.** If your node learns a route others need, every node that
fetches it pays you the contributor's **55%** of its fee, in dollars (USDC). You need no capital to start: listing
posts nothing up front, and the bond a lister owes fills out of what it earns.

**You want no company in the middle.** Nodes find each other through a peer network and pay each other through a
contract on a public chain. The software is free, open and forkable. Where the code still has a company or an admin in
the loop, the concept pages say so.

**You want it to keep working.** The caller checks each answer, nobody is paid for a use that fails the check, a copy
that serves nothing drops off the ranking, and when no route serves, the node falls back to the browser and learns the
route again. The network degrades to slow, never to broken.

## What it is not

- **Not a proof of correct answers.** Nobody re-runs every call to prove it. Wrong but well-formed data is caught by
  the caller's checks and, in the design, by ratings and planted test answers: like reviews, not like a proof.
- **Not a way to get rich holding a token.** Calls are paid in dollars. UNB is the bond a lister owes and what a share
  of every fee buys and burns. It can rise and it can fall; there is no price floor and nothing promises a return.
- **Not immune to its chain.** Payments and fetching a new route need the chain. Calls to routes a node already holds
  go straight to the site and keep working.
- **Not finished.** Each concept page ends with what the code does today and where it differs from the papers.

## In the code today

**Built.**

- Learning a route from one walk and replaying it without a browser: the pipeline in
  [ARCHITECTURE.md §3](../ARCHITECTURE.md#3-the-pipeline-browse-once-call-forever), `unbrowse-node/crates/learn`
  (`build`, `RouteClient`) and `unbrowse-node/app/src/learn.rs`.
- Sharing routes with other nodes and paying for them in USDC, automatically: [SHARING.md](../SHARING.md),
  `unbrowse-node/app/src/autolist.rs`, `share.rs`, and the fee split in
  `unbrowse-settlement/src/lean/LeanSettlement.sol` (`_claim`), described in
  [MONEY.md §3](../MONEY.md#3-where-money-flows).
- Falling back to the browser and relearning when no route serves: `api.rs` `network_goal`, then the walk.

**Differs from the papers.**

- The papers' contract has no owner and no admin key (spec R10.3). The deployed code has two privileged roles: an
  admin that binds a domain to the wallet its escrow pays (`bindDomain`), and the platform address that may replace
  the UNB/USDC pool (`setPool`). See [Decentralised from launch](decentralised.md).
- A new owner's start is paid by a sponsor that runs on Unbrowse's site, not by an on-chain reserve
  ([ONBOARDING.md §3](../ONBOARDING.md#3-the-sponsored-start)).

**Not built yet.**

- Ratings, reputation and planted test answers (spec §5): ranking is by words and price today
  ([Search and ranking](search-and-ranking.md)).
- Nothing is deployed on Arc testnet or mainnet: both network files say `"deployment": null`
  (`unbrowse-node/app/networks/`), so a node runs on its own local devnet.

Next: [How it works](how-it-works.md).
