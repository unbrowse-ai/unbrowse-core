# Search and ranking

When more than one contributor has listed a route for the same thing, something has to choose which entry to call. In
the papers the software does it, the way an app store ranks search results: no human picks, and no amount of money
buys the top slot ([*Keeping the Map True*](../../papers/selection.md), spec §3.1 and §5).

## How the papers choose

- **Scope and recall.** Candidates come from the site the agent named, then are recalled by words (BM25) and by meaning
  (embeddings from a pinned open model), merged (R3.2). Contributors never supply embeddings (R2.24).
- **Price.** Each contributor sets its own price. A client only picks entries whose price fits the agent's budget and
  never pays more than the agent's maximum (R3.3).
- **Reputation.** Built from ratings left by agents that *paid* for the route, each weighted by the payer's own record:
  its age, its spend, how many routes and sites it paid for. You cannot rate a route you didn't pay for (R5.1, R5.2).
- **The default entry.** Among a route's entries the default is the one with the best weighted pass rate. A challenger
  takes over only when a sequential test shows it beats the default; ties go to the earliest listing, so a copy has to
  work better to win (R5.16, R5.17).
- **A newcomer's share.** 5% of picks go to unverified entries (fewer than 30 counted uses), so a new entry can earn a
  first record (R3.4).
- **No stake in picks.** No rule reads stake or bonds when ranking or picking. A large UNB holding can't buy traffic
  (R3.5, R5.21).

## If a pick fails

The caller tries the next entry, then the next, and finally its own browser (R3.19). Nobody is paid for the entries
that failed. An entry none of whose providers served it in an epoch is **dark**: it is off the ranking for one epoch,
then two, four and so on up to 32 (R7.11, R7.12). A route that stops working stops being picked, quickly.

## Gaming, plainly

Ratings can be pushed, at a cost, the way reviews can on any marketplace. In the papers a rating counts only with a
paid receipt; paying yourself always loses the platform's 5% and the burn's 5%, and the site's 30% on a site you don't
own (spec §4.7); a payer's failure rate is public; and planted test answers (canaries) catch payers who misreport. What
the network does **not** do is re-run every call to prove its answer.

## In the code today

**Built.**

- **Words.** The node ranks by BM25 over what each route does, its site, its path, and the names of its answer's
  fields, with its own routes and other nodes' scored as one list (`unbrowse-node/app/src/rank/mod.rs` `scores`,
  `ranked`; `unbrowse_search`).
- **Scope by site.** `unbrowse_do` with a url asks the peer network for the page's site and tries listings whose
  description says the goal's words (`api/goal.rs` `network_goal`, `goal_words`).
- **The agent's maximum.** A listing over the owner's `max_fetch_usdc` (0.05 USDC by default) is passed over as if it
  weren't offered, and the fee is checked once more on chain before paying (`over_max`;
  [SHARING.md §3](../SHARING.md#3-how-a-caller-finds-pays-for-keeps-and-runs-a-body)).
- **Falling back.** One entry fails, the next is tried, then the browser (`network_goal`).
- **The dark set.** `share::Dark`, on the doubling schedule up to 32 epochs, and providers that serve nothing or the
  wrong bytes set aside on the same schedule (`crates/net/src/providers.rs`).
  [NETWORK.md §8](../NETWORK.md#8-seeding-light-mode-and-the-dark-set).
- **No stake in picks.** Nothing in ranking or picking reads a bond.

**Differs from the papers.**

- **Candidates are tried cheapest first**, not by a reputation score or a default entry (`network_goal` sorts by fee).
  Among entries a site's listings offer for the same goal, the cheapest that passes answers.
- **Matching a listing is by its words.** A listing is a candidate when its description's words are the goal's words, in
  any order (`goal_words`); there is no recall by meaning.
- **One price per contributor**, set on chain with `setFee` for all its entries, and moved by auto pricing at most once
  an epoch ([SHARING.md §6](../SHARING.md#6-fees-and-pricing)). The spec has a price schedule per entry that may depend on
  the payer's record (R3.30, R3.31).
- **Dark state is each node's own and in memory**; a restart starts it afresh. The spec leaves who reports a dark entry
  open (R7.11).

**Not built yet.**

- Embeddings and the pinned model (R2.24), ratings and reputation in the ERC-8004 Reputation Registry (R5.1, R5.2), the
  default entry and its switch test (R5.16 to R5.19), exploration picks for unverified entries (R3.4, R3.36), canaries,
  hidden reports, rebuttals and re-runs (R5.7 to R5.15), and the false-fail gate (R4.26 to R4.29).
- Capacity, which in the spec skips a wallet's entries once they take their day's fees (R3.6, R6.12). See
  [Payments and UNB](payments-and-unb.md).

Related: [Routes and the registry](routes-and-registry.md) · [Payments and UNB](payments-and-unb.md).
