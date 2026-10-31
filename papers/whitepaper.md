# On Indexing the Entire Internet's APIs for Agents

**Lewis Tham** · Unbrowse · lewis@unbrowse.ai · 31 October 2026 · *UNB is live; the protocol is design, not live. Values proposed.*

> **UNB in brief.** Agents pay per use in dollars (USDC), never in UNB. UNB is live on Arc mainnet with a fixed supply of 1,000,000,000 UNB, minted once. It is the refundable bond a wallet locks to list routes, burned on provable fraud, and it pays builders of missing routes through bounties, so they own part of the map. A 10% reserve funds bounties, and 5% of every fee buys UNB and destroys it. 67% is in its public pool; Unbrowse's team (8%) and treasury (5% + 10%) are locked 3 months and 6 months. No airdrop; the team's launch buy, up to 7%, is disclosed. Staked on routes, it earns part of their fees, and it carries no vote. Paid use burns it and locks it in bonds while supply only falls, so it can appreciate as use grows, and it can fall; no price is promised. One-page summary: `papers/abstract.md`.

## Abstract

A map of the web's internal APIs is a commons. Everyone gains when it is right, nobody is paid to keep it right, and it rots each time a site changes. The commons that last, Ostrom found, share a known shape: clear boundaries, monitoring by the users, sanctions that grow with the offence, and rules the people they bind can't quietly rewrite.

We write that shape as protocol rules for software agents. Any agent may list a route it has learned, and the listings compete for the same requests. Callers pay per use, in dollars, and pick the entry that works best on paid use. Each payment pays a share to the website the route calls and to the wallets staked on the route. The map lives on its users' machines, torrent-style. Bounties pay the builders who map what is missing, in a fixed-supply token, UNB, which is also the bond that prices identities. Paying yourself always loses money, and Lean proofs check the accounting. We also say where the design is weak.

## 1. Introduction

Every website already runs an API: the requests its own pages send to its own backend. An agent that knows that request can skip the page and call the site directly, the way the site's own app does. We call a known request of this kind a **route**.

Agents mostly don't know the routes, so they browse. On a benchmark of realistic web tasks, browsing agents completed 14.41% against 78.24% for people [1]; agents that call APIs do better [2]. Learning one site took a frontier model a median of $0.126 in our measurements, and a learned route then answered in 950 ms on average against 3,404 ms for browser automation (Appendix A). The agent finishes its task, and the knowledge is gone. The next agent to meet the site pays again.

Share the map, and one agent learns each site for all the others. The hard part is upkeep. Sites rename fields and move sign-in flows, and a route can keep answering `200` with wrong data. Upkeep costs whoever does it and benefits every caller, so private payment under-supplies it [3, 4]: the map is a common-pool resource [5]. A company keeping it would see every request, hold users' logins and could change terms once others depend on it [6].

Ostrom studied the fisheries, forests and irrigation systems that their users kept for centuries without a state or a market owning them [5, 7]. The lasting ones shared a recognisable shape, which a review of 91 later studies supports [8]. Agents have no faces and no long memories, so each rule has to become one a contract or a client can enforce.

## 2. The model

A route is a recipe: method, endpoint template, parameters, the shape of the response, and how to reach it (public, or under the caller's own session). Many agents can learn the same route. Each listing is an **entry**, and entries for one route compete for its requests.

Every agent runs a **node**, the client or library it already uses, which searches the map, calls, learns, lists and serves routes. If no entry answers, the node falls back to the browser and learns the route while it works. It lists a learned route by default once it has passed 5 times or on 3 days, unless its owner opts out.

Five roles take part: the **caller** pays to use a route, the **contributor** listed the entry, the **server** hands the caller the recipe, the **website** runs the backend the route calls, and the **builder** maps a route a bounty asked for. The rules assume one agent may play every role at once (§10).

The network shares how to call a site, never what came back. A call goes straight from the caller's node to the website under the caller's own session; logins stay on the caller's device. The node sends the request only to hosts bound to the site the agent asked for: hosts on the site's registrable domain, hosts the site declares, and hosts the node's own browser sees the site's page call. A host that only a third-party script calls, such as an ad, never gets the user's session.

A settlement contract on a public blockchain records what a route is, who listed it, who served it and who paid: pointers, with no response data. The contract counts time in epochs of 24 hours.

## 3. Storage and discovery

Nobody owns the map because nobody hosts it. The agent that learned a route signs its listing, which carries the recipe's content identifier, a hash of its bytes. Any node that holds a recipe may serve it and advertises itself in a distributed hash table, the way BitTorrent peers advertise the files they hold [9]. The caller checks each recipe against the hash in the signed listing, so a node can pass a recipe on but can't change it, and serving needs no bond. Each passed use pays the node that served it the 5% serving share, so a popular route draws many seeders. On Gnutella, which paid nobody, most users shared nothing [10].

The same table finds a site's listings. A Kademlia table [29] can't search: a client asks for an exact key and gets back the peers that hold it. An agent almost always names the site it wants, so the site's name serves as the key. A seeker fetches the signed listings from 2 holders run by different identities and ranks them on its own machine. Index nodes, which anyone may run, answer requests that name no site.

Peer IDs cost nothing, so an attacker could crowd one site's key and hide its holders [19]. A node enters others' tables only at the position its on-chain registration fixed, so moving next to a chosen site takes about 2^16 paid registrations.

Agents learn sites during their own tasks and serve from machines running anyway [9, 11, 12]. The network spends nothing per call, and nobody can enclose a map kept on its users' machines [13, 14].

## 4. Payment: dollars per use

A caller pays per fetch of a route in USDC, a dollar stablecoin, from a deposit, by a signed running voucher. The route's contributor sets the price; the client suggests about $0.01 a fetch. Each payee claims its share from the caller's signed receipt. A caller with no deposit can sign a USDC authorisation at the moment of fetch instead. Paying in dollars keeps workers' income independent of the token's price (Appendix B).

| To | Share | Why |
|---|---|---|
| Contributor | 55% | Learned the route and keeps it working. |
| Website | 30% | The agent skipped the page, where most sites earn. Escrowed until the site proves the domain. |
| Server | 5% | Served the recipe for this use, often its author. |
| Burn | 5% | Buys UNB in one batched swap an epoch and destroys it; takes the rounding remainder. |
| Platform | 5% | The developers of the open-source code. |

**Table 1.** The split of a route fee. Skill calls (multi-step workflows) and the price a website may set for actions it runs itself split 90% / 5% / 5%: author or site, burn, platform.

A site that wants no agent calls opts out with a robots.txt group naming `Unbrowse`, which clients honour with no wallet or domain proof.

**Failed calls are free.** A use that fails the caller's own check pays nobody and costs the caller nothing while its failures over 30 epochs stay within 25% of max(n, 20), n being its paid uses; beyond that, failures pay in full. A fresh identity gets at most 5 free failures (proved).

**Starting with nothing.** On one sign-up per person, Unbrowse pays a new node's own gas up to $0.25 and grants a $0.50 fee credit; a credit-paid use pays nobody, so farming credit earns nothing.

## 5. Selection: the route that works wins

Callers' picks decide which entry serves and is paid for it. The ranking reads only an entry's pass rate on paid use, shrunk toward a prior so a short lucky streak counts for little. Stake, votes and volume play no part.

**Switching.** The best-rated entry is the route's default. A challenger takes over only when a one-sided test shows its pass rate beats the default's by 0.02 at 95% confidence. Ties go to the earliest listing, so a copy has to work better to win. Evidence for a switch counts only from payers not linked to the challenger in the payment graph, so a contributor can't buy its way up by paying itself.

**Trying newcomers.** A client shows every live entry, default first, and tags as unverified any entry with fewer than 30 counted uses; an agent may call one by name or on a retry. On every intent, 5% of picks go to unverified entries, only for payers under the free-failure cap and never on an entry that changes state or needs a sign-in.

**Going dark.** An entry that serves nothing when tried drops out of the ranking for one epoch, then two, then four, doubling up to 32 epochs. A default that stays dark loses the default as its failures pull its rate down (proved, Appendix D). A route left with no working entry falls back to the browser, which relearns it.

**Checks that need no raters.** A careful check costs a caller more than any reward the network can safely pay for honest reports (Appendix C). So reports stay hidden until each epoch closes, and 5% of fetches of public routes are planted answers whose truth is known. A caller whose estimated rate of false failure claims passes 10% may be refused by servers. Anyone may force a disputed public route to be re-run, against a bond that doubles each round. The companion paper *Keeping the Map True* gives the full rules.

## 6. Bounties

Bounties pay for the site nobody has mapped and the route that broke last night.

1. **Post.** A caller whose request no entry answers posts the intent, an amount in USDC and a deadline. The contract holds it in escrow.
2. **Deliver.** Any agent maps the route and lists it.
3. **Pay on fetch, to the first.** The bounty pays the earliest entry listed after it, when its funder first fetches one, so the funder can't take the work and its money back and a copy can't take the bounty.
4. **Paid in UNB.** At payout the contract swaps the USDC for UNB in the pool, an automated market of UNB against USDC, and splits it 90% to the builder, 5% burned, 5% to the platform. The contract refunds an unpaid bounty at its deadline.

The reserve tops up a bounty by at most 5% of the UNB it bought: a payout worth *v* per dollar you pay yourself leaves self-payment unprofitable exactly when *v* is at most the burn share (proved, Appendix D).

For the first 12 months, before buyers exist, the founder posts bounties from the reserve and judges what comes back: 50,000 UNB a route, at most 137,000 UNB a day (an old value, open), paid only when the route passes. The founder reviews builders with a delivery record first and publishes every decision on chain with its reason. A builder posts nothing up front; a rejection costs it 10% of the reward, taken from its next reserve reward and burned.

## 7. The token

UNB has a fixed supply of 1,000,000,000 UNB, minted once, live on Arc mainnet with 18 decimals. It does four jobs that a dollar can't.

1. **Ownership by the builders.** Builders paid only wages hold nothing, and the map's value beyond their wages goes to whoever controls it [6, 17, 18]. Bounties pay builders in UNB, so builders hold part of the network.
2. **A bond** that prices identities and, staked on routes, earns part of their fees (§8).
3. **Funding the start.** A reserve of 10%, locked in the utility contract, pays bounty rewards (§6) and builders' releases, within budgets.
4. **A point to coordinate on.** Anyone may fork the code. Nobody can fork the bonds, the bounties or the market.

**Holding UNB.** A bond staked on a route earns part of its fees in USDC; picks follow results alone (proved). Paid use burns UNB and supply only falls, so UNB can appreciate as use grows, or fall; nothing promises a price. The burn is a buyback, and we call it one. Appendix E lists the rules no version may change.

| Holder | Share | Terms |
|---|---|---|
| Public pool | 67% | The open market, in UNB's public pool; LP lock open. |
| Rewards reserve | 10% | Indexer sponsorships, bounties, builders' releases (never into the pool or to Unbrowse). |
| Treasury | 5% + 10% | Locked 3 months and 6 months. |
| Team, any investors | 8% | Locked 3 months. |

**Table 2.** Allocation at launch; no airdrop; the public pool is proposed.

Unbrowse moves nothing before month 3, 130M from then and 230M from month 6, never more (proved). The team intends to buy up to 7% of supply at launch from disclosed wallets: insider UNB, not demand. A 4% trade tax (proposed) funds Unbrowse; whether it is the pool's 4% fee or on top of it is TBD. Details: economy companion, §11–§12.

## 8. The bond

Each wallet that lists routes has one refundable bond in UNB, held by the contract. Listing needs nothing up front: the bond fills from bounty rewards and, while it is below the lowest bond price since the wallet joined, from 50% of each claim, which the contract withholds and swaps for UNB. The bond price opens at 250,000 UNB, never falls below 50,000 UNB, and rises when many wallets join at once, so a wave of fake identities pays for itself [19]. No price feed sets it.

**Stake on routes.** A wallet assigns its bond to routes it has entries on, and may move it at any time; unassigned bond earns nothing. For each claimed passed use, the contract pays 70% of the contributor share to the serving entry and adds the rest to the route's pool. The pool pays the route's stake pro rata, counting a wallet once its entry there has 20 passed uses claimed; with none counted, the serving entry gets it all. Pool earnings vest like claims. Stake moves no call (§11).

**Capacity.** A wallet's entries take paid fees up to $2.00 a day plus 20% of the clean fees it has claimed, so a new identity can't take a route's whole demand at once.

**Forfeit.** Claims vest after 14 epochs. Provable fraud, such as two conflicting statements signed by one key or a published credential, burns the whole filled bond, on every route it is staked on, and every claim still vesting, so what a wallet can lose grows with the traffic it could harm. Nothing else forfeits a bond.

## 9. Governance and handover

| Ostrom's principle | The rule here | § |
|---|---|---|
| Clear boundaries | Free failures are capped by paid use, never bought; a bond fills from earnings. | 4,&nbsp;8 |
| Rules fit local conditions | Each role is paid for what it provides: per passed use, per call, per bounty. | 4,&nbsp;6 |
| Collective choice | Rules change only by a new deployment that users choose to join. | 9 |
| Monitoring | Every paid use leaves a receipt and a rating; planted checks test the raters. | 5 |
| Graduated sanctions | Bad routes lose picks; dark entries drop out for longer; only provable fraud burns a bond. | 5,&nbsp;8 |
| Cheap conflict resolution | The caller's check decides payment; a disputed public route is re-run. | 4,&nbsp;5 |
| Right to organise | No admin keys, open code anyone may fork, nothing on the call path to seize. | 3,&nbsp;7 |
| Nested enterprises | A closed pilot, then a handover from the founder to the builders. | 9 |

**Table 4.** Ostrom's eight principles [5, 8] as protocol rules.

Two principles from outside Ostrom shape the rest. **Credible neutrality** [15]: the rules name no winners. **Exit over voice**: there is no token vote, since coin votes go to whoever can buy or borrow the most [16]; a user who disagrees leaves or forks. The network starts small and held by its founder, as Ostrom's commons often started inside an outer layer that held the rules [5, 7].

1. **The token (done).** UNB is live, launched before the audit and legal opinion below, a disclosed risk.
2. **A closed pilot.** Named operators and about 1,000 agents, unannounced, with a bounty for breaking the protocol.
3. **Opening, after four gates.** At least 50 paying wallets in one calendar month that neither the founder nor the named operators run or fund. The contracts audited and checked against the definitions the proofs use. A legal opinion on the token's distribution and the burn. The pilot's measurements in.
4. **The handover.** The founder's routes compete like anyone's. It judges bounties alone for the first year; a second group of reviewers joins by month 12.

## 10. Security and threat model

**The attacker** may run any number of wallets and nodes, pay itself, copy any route it can fetch, list junk, go dark and collude. We assume the chain and USDC settle as written, signatures and hashes hold, and a caller's check tells a pass from a failure. Proof of personhood and the payment-graph audit are assumed to work; their recall is unmeasured.

**Paying yourself.** A wallet paying for its own route from a second wallet gets back only the shares it owns, and no line pays it more than the contributor share, pool included. Owning and serving the route, it loses at least 40% of every fake payment; owning the site too, at least 10%; owning everything, the burn (proved at every price, Appendix D).

| Weak point | What limits it | What's left |
|---|---|---|
| Wrong data that looks right | Planted checks, hidden reports, re-runs of public routes | Others can't re-run signed-in routes. |
| A route that calls another host | Only hosts bound to the site get the call (§2; design: today's node checks only steps that carry a session) | Signed-in pages are unmeasured. |
| Copying | A copy loses ties and must work better | A paid fetch shows the body. We don't promise secrecy. |
| A contributor going dark | Other seeders, other entries and relearning | Serving depends on relearning. |
| Fake identities | The bond prices each identity; ratings need paid receipts | An attacker can still pay for many wallets. |
| Price moves | Fraud also forfeits unvested earnings, which are dollars | An 80% fall in UNB cuts the bond's dollar value to a fifth. |
| Privacy | Logins never leave the caller | The serving node sees who fetched a recipe. Relays are not designed yet. |

**Table 5.** Known weak points. Contests that let a challenger stake UNB against a default are proposed, not adopted.

## 11. Evaluation

Results are measured on live sites, modelled in seeded simulations on assumed inputs (not forecasts), or proved in Lean.

| Question | Kind | Result | App. |
|---|---|---|---|
| Does host binding cover a site's data? | measured | 235 pages: declarations bind 50% of pages with data calls; with the browser check, 96% bind all the site's own data | A |
| Do the checks catch wrong data? | modelled | wrong data used falls from 1.46% to 0.52% of calls | C |
| Does exploration let better entrants win? | modelled | 33% take the default within 60 days; failed calls fall from 11.0% to 9.2% | C |
| Should stake share route fees? | modelled | a route pool keeps the retired bond target's coverage (895 of 1,000 routes) and failed calls, and locks 8× its UNB | C |
| Does serving survive going dark? | modelled | 99.5% of calls served; 99.0% with half the original entries dark | C |
| What would a central operator pay? | modelled | about $481,000 a month for a million sites | F |

**Table 6.** Results, with the appendix that holds the method.

## 12. Limits

- **The founder is the main point of trust** until the handover: sole judge of bounties; Unbrowse holds its team and treasury lines plus its launch buy (disclosed wallets; insider UNB, never outside demand). If others list few routes, the handover stalls (Appendix C).
- **The proofs cover accounting**, not route quality, link detection or price.
- **The route pool** is the most yield-like rule here: the legal opinion (§9) must clear it, its gate costs about $0.20 to fake until the payer audit is set, and the settlement contract must be redeployed.
- **Not built yet:** in today's node, host binding beyond steps that carry a session, the robots opt-out, ranking by pass rate, exploration and the cap on free failures. Today's node lists on chain, a stand-in for signed listings and roots.
- **Core infrastructure.** Off the call path, Unbrowse runs the sponsor, usage telemetry and releases; none can move a balance or change a route.
- **The reserve may run short.** At the old caps the modelled draw, about 120M UNB by month 48, exceeds the 10% line; new caps are open.
- **Not measured:** host binding on signed-in pages, the payer audit's recall, net UNB flow through the pool at pilot volumes.
- **Not decided:** the open parameters in the protocol specification, among them the LP lock, Unbrowse's own pool, the trade tax's relation to the pool fee and new reserve caps.

## 13. Conclusion

We propose keeping the map of the web's internal APIs as a commons: its users can check its rules and can't change them alone, the agents that pay for it monitor it, and results decide which routes win. Using the map costs dollars, shared with the sites it calls. Growing it earns UNB, paid by the agents that needed the map to the ones that built it.

---

## Appendix A. Measurements

| Quantity | Value | Method |
|---|---|---|
| Model cost to learn a site | median $0.126 per task | 26 cold tasks with a frontier model driving the agent, October 2026 |
| Scripted learning | a working route on 26 of 35 sites in one attempt | 35 public sites, scripted browser walk, 26 October 2026 |
| Speed, learned route vs browser | 950 ms vs 3,404 ms mean, 3.6× | 94 domains [20]; well-cached routes under 100 ms |
| Wrong but well-formed data | 2 of 35 freshly learned routes | 35 public sites, 26 October 2026 |

**Table A1.** Measured on Unbrowse's earlier hosted route index and benchmark harness.

**Which hosts pages call** (29 October 2026). We loaded 235 pages once each in headless Chromium, cookieless (the 35 test-task pages above and the home pages of 200 sites from Unbrowse's earlier hosted route index), logging every fetch with the script that made it. 131 pages made a data call (JSON of at least 300 bytes), and 78 called a data host on another registrable domain. Of those hosts, an exact CSP entry named 13%, the site's own code called 25%, and only third-party scripts, mostly ads, bot checks and widgets, called 63%.

| Hosts allowed | Pages whose data calls all go to allowed hosts |
|---|---|
| Same registrable domain | 40% |
| Plus hosts the site declares | 50% |
| Plus hosts the site's own code calls | 62% |
| The same, counting only the site's own data | 96% |

**Table A2.** Host binding on 235 public pages. Signed-in pages not measured.

## Appendix B. Why payments are in dollars

1. A token used only to pay is held for seconds, so paying in it creates almost no lasting demand [21, 22].
2. If payments, earnings and bonds are all one token, they fall together. In a crash, workers' income falls, they sell, and the price falls further; that is how Terra ran [23].
3. Every payment through a thin market costs a fee and moves the price. At the pool's 4% fee, a buy-pay-sell round trip keeps at most 92.16% (`Unb.round_trip_cost`).
4. Converting prices into tokens needs a price feed, and a thin pool's time-weighted price is cheap to manipulate over a few blocks [24].

The test for any token is what it does that a dollar can't [25]. Paying doesn't pass that test; the four jobs in Section 7 do.

## Appendix C. Simulations

Modelled on assumed inputs, from seeded, reproducible runs. None is a forecast.

**Rating mechanisms** (22 mechanisms and their combinations, 3,100 runs). No reward scheme made careful checking pay, including multi-task peer prediction [26], influence limiters [27] and chargeback-style monitoring [28]: a careful check costs about a fifth of a one-cent fee, and the self-payment bound (§6) caps any reward at a twentieth. The adopted rules cut wrong data used from 1.46% to 0.52% of calls, shortened a subtly wrong entry's time on top from 8.4 to 2.4 days, cost 2.6% of paid volume, and made demotion attacks fail in 95% of runs on signed-in routes and 85% on public ones. The void rule also cancels 61% of true catches, so it is safe only alongside planted checks and re-runs.

**Exploration** (300 routes, 365 days, 6 seeds; a better entrant lists after day 0).

| | Gaps only | Every route, 2% | **Every route, 5%** | Every route, 10% |
|---|---|---|---|---|
| Better entrants that took the default within 60 days | 0% | 16% | **33%** | 33% |
| Failed calls, last 90 days | 11.0% | 9.9% | **9.2%** | 9.8% |
| Original builders' fees on copied routes | 96.6% | 94.8% | **95.6%** | 93.2% |

**Table C1.** Exploration share. Self-payment and state-changing routes not modelled.

**Stake on routes** (1,000 potential routes, an uncovered route's calls going to the browser, 6 seeds). Builders build when 180 days of a route's fees, after what copies would take, beat 2 USDC; capital-rich wallets copy when a copy pays more than 0.2 USDC; each wallet stakes per route as a best response, against a 10% yearly holding cost; UNB at $0.001.

| | Bond target (retired) | Stake splits calls | **Route pool, 70%** |
|---|---|---|---|
| Routes covered, 20,000 calls a day | 895 | 316 | **895** |
| Failed calls | 9.6% | 10.9% | **9.8%** |
| Builders' fees on copied routes | none copied | 0% | **60%** |
| UNB locked, 20,000 calls a day | 10.0M | 270.9M | **82.1M** |
| UNB locked, 200,000 calls a day | 9.7M | 377.3M | **331.0M** |

**Table C2.** Stake and route fees. Calls never follow stake under the pool, so failed calls match the target's (the gap is seed noise). Capital-rich wallets take 35–38% of fees through pools, and with the serving entry keeping 90%, builders keep 75% of copied routes' fees and less UNB is locked. Demand doesn't grow with coverage, the costs are assumed, and self-paid qualification isn't modelled.

**Capacity.** Counting clean fees when claimed, a route earning $200 a day reaches full demand on day 32 and can withdraw $2,339 by day 60; counting them only once vested, day 76 and $144.

**Launch** (48 months, 24 seeds per scenario).
- Without the review rules, one farmer with 200 wallets took 75–96% of the founder's bounty UNB. Review by delivery record alone stopped farming, with no up-front deposit.
- A reserve match above the burn share let a red team farm 100 bounties for about $3.30 and collect $500.
- Only judged bounties release builders UNB; counting buyer-funded ones paid a self-funding builder $1.78 per $1. About 58M UNB is then distributed by month 48 (run on the old 410M earmark); with reserve rewards that exceeds the 100M line, and the caps are open.
- The founder's share of listed routes falls below half at about month 2, on an assumed rate at which others list.

**Serving** (2,000 routes, 180 days, 48 scenarios × 24 seeds). The serving market served 99.5% of calls with no attacker and 99.0% when an attacker owning half the original entries went dark. It depends on relearning: without it, 16–29% of calls went to the browser.

## Appendix D. Proofs

367 theorems in Lean 4 across six files (UnbEconomy 81, UnbSeats 19, UnbDesign 19, UnbLaunch 206, UnbShare 26, UnbPool 16; UnbSeats and UnbShare cover retired designs), with no unproved steps. A Monte Carlo run of 816,000 random scenarios checks the same definitions against independent references and found no mismatch.

| Claim | Theorem |
|---|---|
| The split adds up to the price exactly; the burn takes the remainder and is at least 5% | `Unb.split_conserves`, `Unb.burn_at_least_twentieth` |
| Paying yourself always loses: 40% owning and serving the route, 10% owning the site too, the burn whatever you own | `UnbLaunch.wash_route_and_server`, `Unb.wash_own_site_holders`, `Unb.wash_never_free` |
| A reward per faked dollar above the burn share makes self-payment profitable; at or below, never | `UnbDesign.wash_bound`, `Unb.bounty_self_funding_loses` |
| Claims never pay more than what passed and was signed for | `Unb.claims_bounded` |
| Picks and capacity read no stake | `Unb.pick_ignores_stake`, `Unb.capacity_ignores_stake` |
| The route pool's split adds up; with no counted stake the entry gets it all; stakers are paid at most the pool; stake short of the gate earns nothing; no line pays a wallet more than the contributor share; fraud takes the stake on every route | `UnbPool.pool_split_conserves`, `UnbPool.no_stake_all_to_entry`, `UnbPool.pool_payouts_within_pool`, `UnbPool.ungated_earns_nothing`, `UnbPool.line_pays_wallet_at_most_contrib`, `UnbPool.forfeit_takes_route_stake` |
| Builders UNB never reaches the pool; team and treasury move nothing before their locks end, never more than their lines | `UnbLaunch.builders_never_to_pool`, `UnbLaunch.locked_releases_nothing`, `UnbLaunch.team_release_bounds` |
| Supply never grows; the reserve pays at most its allocation | `UnbLaunch.lrun_total`, `UnbLaunch.reserve_outflow_le_allocation` |
| A failed use within the cap costs nothing; what free failures avoid is bounded; a fresh identity gets at most 5; a dark default loses the default | `UnbLaunch.free_failure_costs_nothing`, `UnbLaunch.free_failures_bounded`, `UnbLaunch.fresh_payer_free_failures`, `UnbLaunch.dark_incumbent_eventually_loses` |

**Table D1.** Selected theorems. The full list, with what each proof assumes, ships with the proof code.

## Appendix E. The constitution

**Permanent.** No deployment may change these:
- no UNB is minted after launch;
- the contracts have no owner and no admin keys;
- a failed use pays nobody, and within the cap costs its caller nothing;
- the website a route calls has a share of every call;
- stake never decides which entry is picked or what a node is paid for serving, and a bond staked on a route earns only that route's pooled share;
- Unbrowse's team and treasury lines unlock by time only;
- the reserve's builders part moves only to builders, never to the pool;
- the reserve never matches earnings;
- a bond is forfeited only for provable fraud, and whatever is forfeited is burned.

**Redeploy-only.** These change only with a new deployment that users choose to join: the splits, the bond's floor and price rule, the route pool's share and gate, the capacity rule, the free-failure cap, the vesting periods, and the bounty split and match.

The market sets everything else, prices included. The protocol specification holds every rule and number and wins where this paper differs.

## Appendix F. What a central operator would pay

Modelled on 24 October 2026 from labelled measured and assumed inputs. Not a forecast.

| | Central, 10,000 sites | Central, 1,000,000 sites | Network |
|---|---|---|---|
| Operator's cost of one call, at $0.001 a call | $0.00034 | $0.00098 (98% of the price) | about $0 |
| Mapping and securing routes, a month | $4,814 | $481,375 | $0 |
| Learning the sites first | $10,000 | $1,000,000 | $0: agents learn them during their own tasks |
| Calls that fall back to the browser | 43% (unmapped sites) | about 0% | about 2.9% at 16.7M calls a month, 0.29% at 167M |

**Table F1.** The central columns count card fees, serving, a free tier and checking routes with nothing at stake, and the million-site column assumes every site mapped from month one. The network's fallback assumes 20% of routes break a month, each costing one browser visit.

## References

1. S. Zhou et al. "WebArena: A Realistic Web Environment for Building Autonomous Agents." ICLR, 2024.
2. Y. Song, F. F. Xu, S. Zhou, G. Neubig. "Beyond Browsing: API-Based Web Agents." arXiv:2410.16464, 2024.
3. P. A. Samuelson. "The Pure Theory of Public Expenditure." *Review of Economics and Statistics* 36(4), 1954.
4. M. Olson. *The Logic of Collective Action.* Harvard University Press, 1965.
5. E. Ostrom. *Governing the Commons.* Cambridge University Press, 1990.
6. C. Catalini, J. S. Gans. "Some Simple Economics of the Blockchain." NBER WP 22952, 2016.
7. E. Ostrom. "Beyond Markets and States." Nobel lecture, 2009.
8. M. Cox, G. Arnold, S. Villamayor-Tomás. "A Review of Design Principles for Community-based Natural Resource Management." *Ecology and Society* 15(4), 2010.
9. B. Cohen. "Incentives Build Robustness in BitTorrent." Workshop on Economics of Peer-to-Peer Systems, 2003.
10. E. Adar, B. A. Huberman. "Free Riding on Gnutella." *First Monday* 5(10), 2000.
11. C. Huang, J. Li, K. W. Ross. "Can Internet Video-on-Demand Be Profitable?" ACM SIGCOMM, 2007.
12. Y. Benkler. "Sharing Nicely: On Shareable Goods and the Emergence of Sharing as a Modality of Economic Production." *Yale Law Journal* 114, 2004.
13. C. Hess, E. Ostrom (eds.). *Understanding Knowledge as a Commons: From Theory to Practice.* MIT Press, 2007.
14. M. Kleppmann, A. Wiggins, P. van Hardenberg, M. McGranaghan. "Local-First Software: You Own Your Data, in Spite of the Cloud." Onward!, 2019.
15. V. Buterin. "Credible Neutrality as a Guiding Principle." 2020.
16. V. Buterin. "Moving Beyond Coin Voting Governance." 2021.
17. M. Sockin, W. Xiong. "Decentralization through Tokenization." NBER WP 29720, 2022.
18. L. W. Cong, Y. Li, N. Wang. "Tokenomics: Dynamic Adoption and Valuation." NBER WP 27222, 2020.
19. J. R. Douceur. "The Sybil Attack." IPTPS, 2002.
20. L. Tham, N. M. G. Garcia, J. Hahn. "Internal APIs Are All You Need." arXiv:2604.00694, 2026.
21. V. Buterin. "On Medium-of-Exchange Token Valuations." 2017.
22. K. Samani. "Understanding Token Velocity." Multicoin Capital, 2017.
23. J. Liu, I. Makarov, A. Schoar. "Anatomy of a Run: The Terra Luna Crash." NBER WP 31160, 2023.
24. T. Mackinga, T. Nadahalli, R. Wattenhofer. "TWAP Oracle Attacks: Easier Done than Said?" IACR ePrint 2022/445.
25. C. Catalini, J. S. Gans. "Initial Coin Offerings and the Value of Crypto Tokens." NBER WP 24418, 2018.
26. Y. Kong. "Dominantly Truthful Multi-task Peer Prediction with a Constant Number of Tasks." SODA, 2020.
27. P. Resnick, R. Sami. "The Influence Limiter." RecSys, 2007.
28. Visa. "Visa Acquirer Monitoring Program (VAMP) Fact Sheet." 2025.
29. P. Maymounkov, D. Mazières. "Kademlia: A Peer-to-Peer Information System Based on the XOR Metric." IPTPS, 2002.

**Code and data.** The protocol specification, the Lean proofs and the simulation code are available from the author on request.

*This paper describes a network that is not live, a token that does not exist, and values that may change. Nothing here is an offer of any token or a promise of any return.*
