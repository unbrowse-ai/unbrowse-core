# Learn a route while browsing

Every step driven in the node's browser is recorded, and the node distils the walk into a route. There is no separate
"learn" command: learning is what browsing through the node does, as long as **Map while browsing** is on
(`map_while_browsing`, Settings). With it off, browsing teaches nothing, and `unbrowse_do` with no route answers "the
owner has turned learning off" (`api/goal.rs` `do_goal`).

## Watch it learn

Open **Live** in the native window while the node walks (`window/src/screens/live.zig`, `kept.zig`). It shows:

- the browser's pictures as it walks (pictures only: nothing the browser sends or keeps leaves it);
- the calls the node weighed against the goal ("Weighed 3 of 41 calls against the goal");
- the one it kept, and what picked it.

The kept call, with the chain of calls it depends on and your inputs marked, is the route. The Node screen's agent's
eye shows the same in short. The route then appears on **My routes**.

## What makes a good route

- **Reach the thing directly.** A page that shows the result for one input teaches a route whose input is clear.
- **Do it once, cleanly.** A short, direct walk distils best; wandering adds calls the node must weigh and drop.
- **Let it settle.** The node waits for the page to settle before it weighs the calls.

## When a route stops working

A call never changes its route. When a call fails for want of a session, the node renews the session: the page's own
fresh cookies, a sign-in, or one walk of the route's root page in that site's browser, and the same chain is called
again (`crates/learn/src/client.rs`). Live shows that walk as "Re-walking". One such walk runs per site at a time:
other calls that fail meanwhile fail rather than open another browser.

A route that still fails is learned again from scratch, the way it was learned the first time, never patched from that
walk:

- First the route is called with the values it was learned with, on the session the ladder left. If those still answer,
  the route works and the site turned down the values given: the reply's `notes` says so, and nothing is learned.
- If they fail too, the route is broken. It is **purged** (its record deleted, not set aside) and its page learned again
  from scratch, so the new route starts clean: none of the old one's stats, verdicts or edges come back with it
  (`api/call.rs` `broken`, `purge`).
- `unbrowse_call` learns the page again in the route's own words, calls the new route once with the caller's values, and
  the reply's `relearned` names both routes. `unbrowse_do` learns the goal afresh from its URL and says which route broke
  in `route_failed`.

Only working routes are kept: a broken route live on the network is delisted first, the way its owner would delist it,
since a listing that no longer answers ties up stake and its place for nothing. The route learned in its place is a new
route, listed again by the usual sharing rules once it runs. A delist that doesn't go through (an entry only the owner's
wallet can end) leaves the route as it is, and the reply says why. A write, a socket, another contributor's route and a
call that may have reached the site are never learned again this way. A write the site may already hold is never retried, so it can't be sent twice. The reply's `retry` says
what to do: `as_is` (run it again), `check_first` (ask the site what it holds) or `never` (it landed).

## Sharing it

The node lists the routes it learns by itself (`autolist.rs`), so other nodes can find and use them and pay this node
the contributor's 55% of each fetch fee ([MONEY.md §3](../MONEY.md#3-where-money-flows)). Listing holds nothing up
front; its network fee comes out of the node's balance ([MONEY.md §2](../MONEY.md#2-every-action-that-needs-funds)).

| `share_routes` | What is listed |
|---|---|
| `used` (default) | a route the node's agents keep using: passed on 3 different days or 5 times, the most used first, at most 5 a day |
| `all` | every route once it has run successfully, at most 20 a day |
| `off` | nothing; what is listed stays listed until you delist it |

Nothing is listed before you sign in, and a route learned before your sign-in never is. A route learned from your own
browsing is listed like any other, as its recipe with placeholders. Never listed, in any mode: another contributor's
body, one that reaches an excluded site, one you kept off or delisted, or one whose body would carry anything of the session
(`recipe::of_route`). Set the mode in **Settings**, **Share routes I learn**, or with `unbrowse share used|all|off`;
`unbrowse share` says where each route stands. List one by hand from **My routes** (List it), or keep one off with
`unbrowse share route <id> off`. All of it: [SHARING.md §4](../SHARING.md#4-automatic-sharing).

Related: [Unbrowse a site](unbrowse-a-site.md) · [ARCHITECTURE.md §3](../ARCHITECTURE.md#3-the-pipeline-browse-once-call-forever).

## Filters and next pages

A route takes more than the walk asked for when the walk shows it (`crates/learn/src/paging.rs`,
`crates/learn/src/controls.rs`):

- **From the call's repeats:** a value that climbs is a page number or offset, a value the last answer handed over is a
  token, and a short value a reader changed is a choice. An opaque value keeps the first call's value.
- **From a server-rendered page:** its GET form and the links that change one query key say what it takes.
- **By trying the page:** once a read is learned, the node opens its page in the background and tries its controls one at
  a time (`learn::try_the_page`), opening collapsed panels and putting each toggle back. It leaves alone a page's header
  and footer, dialogs, forms that post, sign-in forms and switches.

Trying the page runs in a new, empty browser profile that is thrown away after, because a click on a signed-in page can
change what an account holds. Nothing there is signed in, so a route that needs a session shows nothing new this way. A
site that refuses an empty profile shows nothing either.

These are the route's optional inputs, with the values the page offers in `options`. An optional input left unset sends
the first call's value, or nothing. When an answer is one page of a list, `result.more` holds the inputs that read on.
