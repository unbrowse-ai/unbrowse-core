# On Indexing the Entire Internet's APIs for Agents

**Lewis Tham** · Unbrowse · lewis@unbrowse.ai · 31 October 2026 · *UNB is live; the network is not open yet. Values may change.*

> **UNB in brief.** Agents pay per use in dollars (USDC), never in UNB. UNB is live on Arc mainnet with a fixed supply of {{supply.total}}, minted once. It is the refundable bond a wallet locks to list routes, burned on provable fraud, and bounties pay builders of missing routes in it, so they own part of the map. {{fees.burn}} of every fee buys UNB and destroys it. {{allocation.public_pool}} is in its public pool and a {{allocation.reserve}} reserve posts listing roots (it pays no bounty; its remaining job is open); Unbrowse's team ({{allocation.team}}) and treasury ({{allocation.treasury_1}} + {{allocation.treasury_2}}) are locked {{vesting.lock_short}} and {{vesting.lock_long}}, with no airdrop. Staked on a route its wallet has checked by use or serving, UNB earns part of that route's fees; it carries no vote. It can appreciate as use grows and it can fall; no price is promised.

## Abstract

A map of the web's internal APIs is a commons. Everyone gains when it is right, nobody is paid to keep it right, and it rots each time a site changes. The commons that last, Ostrom found, share a known shape: clear boundaries, monitoring by the users, sanctions that grow with the offence, and rules the people they bind can't quietly rewrite.

We write that shape as protocol rules for software agents. Agents list the routes they learn, and the listings compete: callers pay per use, in dollars, and pick the entry that works best on paid use. Each paid use pays a share to the website the route calls, and part of the contributor's share to wallets that stake on the route and keep checking it. The map lives on its users' machines, torrent-style. Bounties pay the builders who map what is missing, in a fixed-supply token, UNB, which is also the bond that prices identities. Paying yourself always loses money, and Lean proofs check the accounting.

## 1. Introduction

Every website already runs an API: the requests its own pages send to its own backend. An agent that knows that request can skip the page and call the site directly, as the site's own app does. We call a known request of this kind a **route**.

Agents mostly don't know the routes, so they browse. On a benchmark of realistic web tasks, browsing agents completed 14.41% against 78.24% for people [1]; agents that call APIs do better [2]. Learning one site took a frontier model a median of $0.126 in our measurements, and a learned route then answered in 950 ms on average against 3,404 ms for browser automation (Appendix A). Then the knowledge is gone, and the next agent to meet the site pays again.

Share the map, and one agent learns each site for all the others. The hard part is upkeep. Sites rename fields and move sign-in flows, and a route can keep answering `200` with wrong data. Upkeep costs whoever does it and benefits every caller, so private payment under-supplies it [3, 4]: the map is a common-pool resource [5]. A company keeping it would see every request, hold users' logins and could change terms once others depend on it [6].

Ostrom's lasting commons [5, 7] share a shape that a review of 91 later studies supports [8], but their users had faces and long memories. Agents have neither, so each rule has to become one a contract or a client can enforce. Each mechanism below opens with its problem; Appendix G gives the evidence.

## 2. The model

A route is a recipe: method, endpoint template, parameters, the response's shape, and how to reach it, public or under the caller's own session, with any secret left as a placeholder the caller's node fills. Each listing of a route is an **entry**, and a route's entries compete for its requests.

Every agent runs a **node**, the client or library it already uses, which searches the map, calls, learns, lists and serves routes. People should get value before they touch crypto, so it starts local: with no account, the node learns and calls its owner's routes, and nothing leaves the machine. Signing in with email, Google or a wallet joins the network with USDC alone; the app registers its identity unseen, and listing and earning start then; verifying is the one switch.

Five roles take part: the **caller** pays to use a route, the **contributor** listed the entry, the **server** hands the caller the recipe, the **website** runs the backend the route calls, and the **builder** maps a route a bounty asked for.

The network shares how to call a site, never what came back. A call goes straight from the caller's node to the website under the caller's own session, and only to hosts bound to the site (its registrable domain, hosts it declares, hosts its own pages call), so an ad's host never gets the session.

A settlement contract on a public blockchain records who listed, served and paid for each route: pointers, with no response data. It counts time in epochs of {{time.epoch}}.

## 3. Storage and discovery

Nobody owns the map because nobody hosts it: agents serve it from machines running anyway [9, 11, 12], so there is no server to shut down and nobody can enclose it [13, 14]. Each recipe is named by its content identifier, a hash of its bytes; the agent that learned it signs a listing carrying that hash, and the listing's root goes on chain. Any node that paid for a recipe may seed it, posting a provider record under the hash in a distributed hash table, as BitTorrent peers do [9]. The caller checks the bytes against the signed listing and never pays for or uses a mismatch, so a seeder can pass a recipe on but can't swap it, and serving needs no bond. Payment follows the listing, whoever serves: the server earns the {{fees.server}} serving share, the credited contributor the entry share and the route's verifiers the pool. Copies spread with demand; on Gnutella, which paid nobody, most users shared nothing [10].

The same table finds a site's listings by the site's name: a Kademlia table [29] can only look up an exact key, and an agent almost always names the site it wants. A seeker fetches signed listings from {{dht.listing_sources:n}} holders run by different identities and ranks them itself.

A node's position in the table is fixed by its on-chain registration, so crowding one site's key to hide its holders [19] takes about 2^{{dht.position_bits:n}} paid registrations.

## 4. Payment: dollars per use

Dollars keep workers' income off the token's price (Appendix B), so a caller pays per fetch in USDC from a deposit, by a signed running voucher. The route's contributor sets the price, and picks read it, so entries that work equally well compete it down toward the cost of serving; the only floor is {{fees.smallest_unit}}. Each payee claims its share from the caller's signed receipt.

| Contributor | Website | Server | Burn | Platform |
|---|---|---|---|---|
| {{fees.contributor}} | {{fees.website}} | {{fees.server}} | {{fees.burn}} | {{fees.platform}} |

**Table 1.** The split of a route fee. The website's share waits in escrow until the site proves its domain; the burn buys UNB once an epoch, destroys it and takes the rounding remainder. Skill calls and a site's own actions split {{fees.skill_author}} / {{fees.skill_burn}} / {{fees.skill_platform}} to author or site, burn and platform.

A site opts out of agent calls with a robots.txt group naming `Unbrowse`; clients honour it with no wallet or domain proof.

**Failed calls are free**, so trying a route costs nothing, while a caller's failures stay within {{refund.max_fail_rate}} of its paid uses; beyond that they pay in full, so false failures buy nothing. A fresh identity gets at most 5 (proved).

**No subsidy.** Payers already hold USDC, which is also Arc's gas, so every writer pays its own writes; the node pays route fees without asking, up to {{agent.max_fetch}} a fetch.

## 5. Selection: the route that works wins

Ranking by stake would sell traffic to capital, so callers' picks decide which entry is paid. The ranking reads only an entry's pass rate on paid use, shrunk toward a prior so a lucky streak counts for little.

**Switching.** The best-rated entry is the route's default. A challenger takes over only when a one-sided test shows its pass rate beats the default's by {{ranking.switch_margin:n}} at {{ranking.switch_confidence}} confidence. Ties go to the earliest listing, so a copy has to work better, and evidence counts only from payers the payment graph doesn't link to the challenger, so paying yourself buys no rank.

**Trying newcomers.** A better newcomer needs evidence to win, so on every intent {{ranking.exploration_share:pct}} of picks go to entries with fewer than {{ranking.unverified_uses:n}} counted uses, only for payers whose failures are free (R5.18).

**Going dark.** An entry that serves nothing drops out of the ranking for one epoch, then two, doubling up to {{liveness.penalty_cap}}; a dark default loses the default (proved, Appendix D), and the browser relearns a route left with no working entry.

**Checks that need no raters.** A careful check costs a caller more than any safe reward (Appendix C), so the rules add checks that need none: hidden reports, planted answers, a false-failure gate and bonded re-runs, set out in the companion paper *Keeping the Map True*.

## 6. Bounties

Per-use fees pay nothing for an unmapped site; bounties do. A bounty is a **stake**: UNB locked on a route that doesn't exist yet.

1. **Post.** Any holder locks UNB for an intent ("index facebook"), in multiples of {{bounty.minimum}}, with no fee. Bounties never expire; withdrawing waits {{claims.unbond}}.
2. **The poster verifies by use.** A builder reports its route; nobody judges it. The stake releases only on the poster's own paid call to the entry at the route's fee whose signed line names that stake and that report, so faked calls, copies and spare reports get nothing. The node reports, releases on use and answers before the window ends by default, each step judged by its agent (R8.32 to R8.35).
3. **Release, in UNB.** {{bounty.builder_share}} of the stake goes to the builder, staked on the route as its bond, of which {{bounty.burn}} of the stake is burned and {{bounty.platform}} goes to the platform. The rest stays staked on the route in the poster's name, earning like any stake (§8); if the route fails, it moves to the next verified route on the same terms.

Self-dealing only moves the poster's own UNB and loses the burn and platform shares (proved, Appendix D). Silence on a report past {{bounty.respond_window}} burns the stake; a decline is free and public; a verified builder's fraud burns none of it. No reserve pool: the founder posts bounty from its own UNB, like anyone.

## 7. The token

UNB does four jobs that a dollar can't.

1. **Ownership by the builders.** Builders paid only wages hold nothing, and the map's value beyond their wages goes to whoever controls it [6, 17, 18]; bounties paid in UNB leave builders holding part of the network.
2. **A bond** that is stake on routes: it backs them, earns part of their fees, and is what a fraud proof takes (§8).
3. **Funding the start.** Holders fund missing routes by staking bounties from their own UNB (§6); nothing is drawn from a pool. A reserve of {{allocation.reserve}}, locked in the utility contract, posts listing roots; what else it does, or its removal, is open.
4. **A point to coordinate on.** Anyone may fork the code. Nobody can fork the bonds, the bounties or the market.

The burn is a buyback, and we call it one; nothing promises a price.

| Holder | Share | Terms |
|---|---|---|
| Public pool | {{allocation.public_pool}} | Open market; LP lock open. |
| Rewards reserve | {{allocation.reserve}} | Listing roots; pays no bounty; remaining job open (never into the pool or to Unbrowse). |
| Treasury | {{allocation.treasury_1}} + {{allocation.treasury_2}} | Locked {{vesting.lock_short}} and {{vesting.lock_long}}. |
| Team, any investors | {{allocation.team}} | Locked {{vesting.lock_short}}. |

**Table 2.** Allocation at launch; no airdrop; the public pool is {{allocation.public_pool:status}}.

Unbrowse moves nothing before month {{vesting.lock_short:n}}, 130M from then and 230M from month {{vesting.lock_long:n}}, never more (proved). The team intends to buy up to {{allocation.team_launch_buy_max}} of supply at launch from disclosed wallets: insider UNB, not demand. A {{pool.trade_tax}} trade tax ({{pool.trade_tax:status}}) funds Unbrowse; whether it is the pool's {{pool.fee}} fee or on top of it is TBD.

## 8. The bond and the verifiers

Identities cost nothing to make, and capital up front would keep builders out, so each listing wallet's one refundable bond is exactly the UNB it has staked on routes, starting at zero. It fills from the builder's part of released bounties and from {{bond.withheld_share}} of every claim, swapped and staked on the claim's routes, and from top-ups. It has no price, floor or target. A fake identity [19] has no stake, so it earns nothing from route pools, backs no route and puts no backer at risk; splitting stake across identities earns no more, and picks read no stake (R6.37).

**Verifiers.** A bonded wallet may stake on any route; stake taken off cools, earning nothing, for {{claims.unbond}}. Of each claimed passed use's contributor share, the contract pays {{route_pool.entry_share}} to the serving entry and pools the rest for the route's verifiers, pro rata to stake. Stake counts only while its wallet has a claimed check of the route from using or serving it (with ongoing checks coming from frequent and recent users who stake on working routes): a passed use another identity paid its entry, or one it paid another identity's entry at the listed price, possibly from a fresh wallet servers can't recognise; a node may verify by use, staking where its agent pays. With no stake counted, the entry gets the whole share.

**Why verifiers.** Capital earns only by paying to check a route, which keeps a live record on quiet routes and moves stake to routes that pay; capital-rich wallets' share of fees fell from 38.5% under an entry gate to 19.2% (modelled, Appendix C). A quiet route's pool can't pay for checks, so its builder keeps the whole share with no fixed clock: 895 of 1,000 routes stayed covered at 20,000 calls a day, against 710 for an open pool. A check vouches for one exact recipe, named by its content identifier and paid only if the body matches the signed listing, so a server serving another recipe under one version convicts itself. A holder that wants pool earnings verifies a route itself. Every money rule is in the contract and no pick reads stake, so peers on old clients lose nothing.

**Capacity.** A wallet's entries take paid fees up to {{capacity.base}} a day plus {{capacity.clean_share:pct}} of the clean fees it has claimed, so a new identity can't take a route's whole demand at once.

**Forfeit.** Claims vest after {{claims.vest}}. A fraud proof, committed, then revealed so nobody can front-run its reporter, forfeits the fraudster's whole bond and its unvested claims. The first committed prover gets {{fraud.reporter_share}} of the fraudster's own bond, so reporting yourself still loses the rest, which is burned. Two conflicting signed statements also take the stake of backers whose checks went through the fraudulent entry, so they answer for what they reviewed, up to {{fraud.backing_cap}} times the fraudster's bond: a fraudster with nothing at stake burns no one else's stake. The proof marks those backers for {{fraud.mark_epochs}}, burning their pool earnings meanwhile. A leaked credential or a self-retracted version spares backers, and a juror vote may release their stake but never convict. Nothing else forfeits a bond.

**Leaked credentials.** A leaked key hurts the site, and proving a leak by publishing the bytes would leak it again. So nodes scan the exact bytes before listing, verifiers scan what they fetch, and a zero-knowledge proof against a pinned detector shows the match without the key; the entry comes down, the site's domain is alerted, and the leaker's bond is the only penalty (R6.36).

## 9. Governance and handover

| Ostrom's principle | The rule here |
|---|---|
| Clear boundaries | Free failures capped by paid use; a bond filled from earnings. |
| Rules fit local conditions | Each role paid for what it provides. |
| Collective choice | Rules change only by a deployment users choose to join (Appendix E). |
| Monitoring | Receipts and reports on paid use; verifiers' paid checks; planted answers. |
| Graduated sanctions | Lost picks; longer drop-outs; burns only for provable fraud. |
| Cheap conflict resolution | The caller's check decides payment; disputed public routes are re-run. |
| Right to organise | No admin keys; forkable code; nothing on the call path to seize. |
| Nested enterprises | A closed pilot, then a handover from founder to builders. |

**Table 4.** Ostrom's eight principles [5, 8] as protocol rules.

Two principles from outside Ostrom shape the rest: **credible neutrality** [15], so the rules name no winners, and **exit over voice**, so a user who disagrees forks, with no token vote for whoever can buy or borrow the most [16].

1. **The token (done)**, launched before the audit and legal opinion below, a disclosed risk.
2. **A closed pilot.** Named operators and about {{launch.pilot_agents:n}} agents, unannounced, with a bounty for breaking the protocol.
3. **Opening, after three gates:** an audit of the contracts against the proofs' definitions, a legal opinion on the token's distribution and the burn, and the pilot's measurements.
4. **The handover.** The founder's routes compete like anyone's. Nobody judges bounties, so there is no reviewer to hand over: each poster verifies by its own call.

## 10. Security and threat model

**The attacker** may run any number of wallets and nodes, pay itself, copy any route it can fetch, list junk, go dark and collude. We assume the chain and USDC settle as written, signatures and hashes hold, a caller's check tells a pass from a failure, and proof of personhood and the payment-graph audit work, though their recall is unmeasured.

**Paying yourself.** A wallet paying its own route from a second wallet gets back only the shares it owns, pool included. Owning and serving the route, it loses at least 40% of every fake payment; owning the site too, at least 10%; owning everything, the burn (proved, Appendix D).

| Weak point | What limits it | What's left |
|---|---|---|
| Wrong data that looks right | Planted checks, hidden reports, re-runs | Nobody else can re-run signed-in routes. |
| A route that calls another host | Only hosts bound to the site get the call (§2; today's node checks only steps with a session) | Signed-in pages are unmeasured. |
| Price moves | Fraud also forfeits unvested dollar earnings | An 80% fall in UNB cuts the bond's dollar value to a fifth. |
| Privacy | Logins never leave the caller | The serving node sees who fetched a recipe; relays are undesigned. |

**Table 5.** Known weak points.

## 11. Evaluation

| Question | Kind | Result | App. |
|---|---|---|---|
| Does host binding cover a site's data? | measured | 235 pages: declarations bind 50% of pages with data calls; with the browser check, 96% bind all the site's own data | A |
| Do the checks catch wrong data? | modelled | wrong data used falls from 1.46% to 0.52% of calls | C |
| Does exploration let better entrants win? | modelled | 33% take the default within 60 days; failed calls fall from 11.0% to 9.2% | C |
| Does serving survive going dark? | modelled | 99.5% of calls served; 99.0% with half the original entries dark | C |
| What would a central operator pay? | modelled | about $481,000 a month for a million sites | F |

**Table 6.** Results, measured, modelled on assumed inputs, or proved, with their appendix.

## 12. Limits

- **The founder is the main point of trust** until the handover: holding Unbrowse's locked lines and its launch buy, and bounty stakes across many routes on the same terms as anyone's (§6, §7). If others list few routes, the handover stalls (Appendix C).
- **The proofs cover accounting**, not route quality, link detection or price.
- **The route pool** is the most yield-like rule here, paid only from route fees, and needs a redeployed settlement contract. Checks cost verifiers 35% of contributor fees at 200,000 calls a day (modelled).
- **Not built yet** in today's node: host binding beyond steps with a session, the robots opt-out, ranking by pass rate, exploration and the free-failure cap; it lists on chain, standing in for signed listings and roots.
- **The reserve may run short:** the modelled draw at the old caps, about 120M UNB by month 48, exceeds its {{allocation.reserve}}; new caps are open.
- **Copies off the network.** Nothing stops a payer sharing a recipe elsewhere.
- **Not measured:** host binding on signed-in pages, the payer audit's recall, net UNB flow through the pool at pilot volumes.
- **Not decided:** the specification's open parameters, such as the LP lock.

## 13. Conclusion

The map of the web's internal APIs can be kept as a commons: its users check its rules and can't change them alone, paying agents monitor it, and results decide which routes win. Use costs dollars, shared with the sites it calls; growth earns UNB for those who built it.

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
3. Every payment through a thin market costs a fee and moves the price. At the pool's {{pool.fee}} fee, a buy-pay-sell round trip keeps at most 92.16% (`Unb.round_trip_cost`).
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

**Stake on routes** (1,000 potential routes, an uncovered route's calls going to the browser, 6 seeds, 365 days). Builders build when 180 days of a route's fees, after what copies would take, beat 2 USDC; capital-rich wallets copy when a copy pays more than 0.2 USDC; each wallet stakes per route as a best response, against a 10% yearly holding cost; UNB at $0.001. Letting stake split calls instead covered 316 routes against 895, failed 10.9% of calls against 9.6%, and left builders nothing on copied routes, so stake earns from a pool and moves no call.

| At 20,000 calls a day | Gate: 20 passed uses on the staker's entry | Open pool | **Verifiers, a check every 4 days** | Verifiers, a check a day |
|---|---|---|---|---|
| Routes covered (of 1,000) | 895 | 710 | **895** | 895 |
| UNB locked | 82.1M | 97.4M | **78.3M** | 65.1M |
| Fees to capital-rich wallets | 38.5% | 20.5% | **19.2%** | 16.9% |
| Builders' share of pools with outside stake | 8% | 1% | **10%** | 12% |

**Table C2.** Whom the route pool pays; the serving entry keeps {{route_pool.entry_share}} in every column. An open pool loses coverage at low volume. Under verifiers a quiet route's pool can't pay for checks, so outside stake stays off it and its builder keeps the whole contributor share. At 200,000 calls a day every design covers all 1,000 routes, but a check every 4 days costs 35% of contributor fees, against 6–9% for the designs without checks, and daily checks 82%. A check's fee to the route isn't counted, which is conservative for builders. Demand doesn't grow with coverage and the costs are assumed. Fraud and marks aren't modelled; their bounds are proved (Appendix D).

**Capacity.** Counting clean fees when claimed, a route earning $200 a day reaches full demand on day 32 and can withdraw $2,339 by day 60; counting them only once vested, day 76 and $144.

**Launch** (48 months, 24 seeds per scenario).
- These runs tested the reserve bounties and match that spec §80 retired: unreviewed, one 200-wallet farmer took 75–96% of the founder's bounty UNB; a match above the burn let a red team turn $3.30 into $500; buyer-funded releases paid a self-funder $1.78 per $1. Bounty draw nothing from the reserve.
- The founder's share of listed routes falls below half at about month 2, on an assumed rate at which others list.

**Serving** (2,000 routes, 180 days, 48 scenarios × 24 seeds). The serving market served 99.5% of calls with no attacker and 99.0% when an attacker owning half the original entries went dark. It depends on relearning: without it, 16–29% of calls went to the browser.

## Appendix D. Proofs

447 theorems in Lean 4 across seven files (UnbEconomy 99, UnbSeats 19, UnbDesign 19, UnbLaunch 209, UnbShare 26, UnbPool 26, UnbVerify 49; UnbSeats and UnbShare cover retired designs), with no unproved steps. A Monte Carlo run of 821,000 random scenarios (510,000 on the economy, 311,000 on the launch rules) checks the same definitions against independent references and found no mismatch; it does not cover the route pool, verifiers or the free-failure cap.

| Claim | Theorem |
|---|---|
| The split adds up to the price exactly; the burn takes the remainder and is at least 5% | `Unb.split_conserves`, `Unb.burn_at_least_twentieth` |
| Paying yourself always loses: 40% owning and serving the route, 10% owning the site too, the burn whatever you own | `UnbLaunch.wash_route_and_server`, `Unb.wash_own_site_holders`, `Unb.wash_never_free` |
| A reward per faked dollar above the burn share makes self-payment profitable; at or below, never | `UnbDesign.wash_bound` |
| A poster that builds and verifies its own bounty loses the burn and platform shares | `Unb.bounty_self_dealing_loses`, `Unb.bounty_self_dealing_strict` |
| Claims never pay more than what passed and was signed for | `Unb.claims_bounded` |
| Picks and capacity read no stake | `Unb.pick_ignores_stake`, `Unb.capacity_ignores_stake` |
| A new bond is zero; a wallet with no stake earns nothing from a pool; splitting stake across identities earns no more; withholding stakes half of every claim | `UnbPool.fresh_bond_zero`, `UnbPool.zero_stake_earns_nothing`, `UnbPool.split_many_earns_no_more`, `UnbPool.stake_fill_is_halves` |
| The route pool's split adds up; with no counted stake the entry gets it all; stakers are paid at most the pool; no line pays a wallet more than the contributor share; fraud takes the fraudster's stake on every route | `UnbPool.pool_split_conserves`, `UnbPool.no_stake_all_to_entry`, `UnbPool.pool_payouts_within_pool`, `UnbPool.line_pays_wallet_at_most_contrib`, `UnbPool.forfeit_takes_route_stake` |
| Lapsed stake earns nothing; a self-paid or underpriced check never counts, and a check never pays its checker back | `UnbVerify.lapsed_earns_nothing`, `UnbVerify.self_paid_never_counts`, `UnbVerify.underpriced_check_never_counts`, `UnbVerify.check_never_free` |
| Backers lose only stake that checked through the fraudulent entry, at most the cap times the fraudster's bond, nothing if that bond is empty or the fraud a credential leak or retracted, and never a whole bond; a vote never convicts | `UnbVerify.unreviewed_loses_nothing`, `UnbVerify.backing_within_cap`, `UnbVerify.zero_bond_burns_no_backer`, `UnbVerify.credential_takes_nothing`, `UnbVerify.retraction_spares_backers`, `UnbVerify.no_wallet_slashed_whole`, `UnbVerify.vote_never_convicts` |
| The first commitment wins the reporter's share, paid only from the fraudster's own bond, so reporting yourself loses; a marked wallet collects nothing; a leak takes only the leaker's bond, and a taken-down entry is paid no later line | `UnbVerify.first_commit_wins`, `UnbVerify.reporter_from_own_bond`, `UnbVerify.self_report_loses`, `UnbVerify.marked_collects_nothing`, `UnbVerify.leak_takes_only_leaker`, `UnbVerify.takedown_pays_no_later_line` |
| Team and treasury move nothing before their locks end, never more than their lines (the retired builders part never reached the pool, history) | `UnbLaunch.locked_releases_nothing`, `UnbLaunch.team_release_bounds`, `UnbLaunch.builders_never_to_pool` |
| Supply never grows; the reserve pays at most its allocation | `UnbLaunch.lrun_total`, `UnbLaunch.reserve_outflow_le_allocation` |
| A failed use within the cap costs nothing; what free failures avoid is bounded; a fresh identity gets at most 5; a dark default loses the default | `UnbLaunch.free_failure_costs_nothing`, `UnbLaunch.free_failures_bounded`, `UnbLaunch.fresh_payer_free_failures`, `UnbLaunch.dark_incumbent_eventually_loses` |

**Table D1.** Selected theorems. The full list, with what each proof assumes, ships with the proof code.

## Appendix E. The constitution

**Permanent.** No deployment may change these:
- no UNB is minted after launch;
- the contracts have no owner and no admin keys;
- within the free-failure cap, a failed use pays nobody and costs its caller nothing; beyond it, it pays as a passed one;
- the website a route calls has a share of every detail fee;
- stake never decides which entry is picked or what a node is paid for serving, and a bond staked on a route earns only that route's pooled share;
- Unbrowse's team and treasury lines unlock by time only;
- the reserve never matches earnings and pays no bounty;
- only a fraud proof forfeits a bond or any part of it, a vote may only release what a proof froze, and whatever is forfeited is burned, except the reporter's share of the fraudster's own bond.

**Redeploy-only.** These change only with a new deployment that users choose to join: the splits, the bond as stake only with the withheld share, the route pool's share and check window, the reporter's share and the mark, the capacity rule, the free-failure cap, the vesting periods, and the bounty minimum and release split.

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

## Appendix G. Design rationale

Each mechanism, the problem it answers, why this design beat the obvious alternative, and the evidence: *measured* (Appendix A), *modelled* (Appendix C, assumed inputs), *proved* (Appendix D), or argument only. Rule numbers point into the protocol specification.

| Mechanism | Problem | Why this design | Evidence | Rule |
|---|---|---|---|---|
| Learning routes while browsing; calling the site directly | Agents browse slowly, and each relearns the same site | The agent that meets a site learns it during its own task, so no crawler maps the web first; the call leaves the caller's machine under its own session, so logins stay there | Measured: 950 ms against 3,404 ms; a median $0.126 to learn a site | R2.8 |
| Content identifiers | Anyone may serve a recipe, so a server could swap it | A recipe is named by its hash and paid only if the bytes match the signed listing, so no server needs trust | Client rule; the hash covers the exact canonical bytes | R2.4, R2.5, R7.19 |
| Signed listings, on-chain roots, earliest credited | A copy could take the credit; a chain write per listing costs gas | One root covers any number of listings, and the earliest root holding a hash wins credit | Modelled: original builders kept 95.6% of fees on copied routes (Table C1) | R2.14–R2.20 |
| Hash-keyed table and seeding | A hosted map can be shut down or enclosed; unpaid peers share nothing | Anyone who paid for a recipe may seed it under its hash and earns the {{fees.server}} serving share | Modelled: 99.5% of calls served, 99.0% with half the original entries dark | R7.1, R7.6, R7.18–R7.20 |
| Picks by results, not stake | Stake-weighted ranking sells traffic to capital | Pass rate on paid use with a switch margin; no pick reads stake | Proved: `Unb.pick_ignores_stake`. Modelled: stake splitting calls covered 316 routes against 895 | R5.17, R5.21 |
| Exploration | A better newcomer never collects evidence | {{ranking.exploration_share:pct}} of picks on every intent go to unverified entries, only for payers whose failures are free, never on state-changing or signed-in calls | Modelled: 33% of better entrants took the default in 60 days, against 0% | R5.18 |
| Pass or fail checked in code | Paid raters don't check, and rewards for honesty can be farmed | The caller's client checks status, host, schema and a result and signs the outcome | Modelled: no reward among 22 mechanisms made checking pay; the adopted checks cut wrong data from 1.46% to 0.52% | R3.17 |
| Free failures under a cap | Paying for failures deters use; uncapped free failures invite false ones | A failure is free within {{refund.max_fail_rate}} of max(n, {{refund.min_lines:n}}) paid uses, with no history needed, unlike the earned refund right it replaced | Proved: `free_failure_costs_nothing`, `fresh_payer_free_failures`, `free_failures_bounded` | R4.20–R4.22 |
| The split and site escrow | Sites lose the page view; a contributor could pay itself | {{fees.website}} to the site, escrowed until it proves the domain; every share a self-payer doesn't own is lost | Proved: Table D1 (`Unb.wash_never_free`) | R4.1 |
| Buy-and-burn | A fixed supply needs a link to use without issuance | {{fees.burn}} of each fee buys UNB once an epoch and destroys it; no self-payer recovers it | Proved: supply never grows. Effect on price unproven | R4.6 |
| The entry bond | Identities are free, but capital up front keeps builders out | Stake on routes only, from zero, filled from bounties and {{bond.withheld_share}} of claims; no price, floor or feed; a fake identity has no stake, so it earns no pool fees and backs nothing | Proved: `UnbPool.zero_stake_earns_nothing`, `UnbPool.split_many_earns_no_more` (Table D1); modelled (old priced bond): ×0.21 in dollars after an 80% fall | R6.1–R6.11, R6.37 |
| Capacity | A new identity could take a route's whole demand | Paid fees a day grow with clean fees claimed, never with stake | Proved: `Unb.capacity_ignores_stake`. The payer audit is OPEN | R6.12, R6.13 |
| Vesting and unbonding | A wallet could cheat and leave | Claims vest {{claims.vest}}, the proof window; bonds unbond over {{claims.unbond}} | Proved: `Unb.forfeit_spares_vested` | R6.14 |
| Fraud only when provable | Slashing for wrong data needs a judge | Only conflicting signatures or a leaked credential forfeit; ranking handles wrong data | Rule; wrong data on signed-in routes stays possible | R6.15–R6.17 |
| Leaked credentials | A leaked key hurts the site; proving the leak by publishing the bytes would leak it again | Placeholders filled from the vault; a pinned scan before listing and by verifiers; a zero-knowledge proof against detector version *v*; takedown and a domain alert; only the leaker's bond | Proved: `leak_takes_only_leaker`, `takedown_pays_no_later_line`. False-positive rates measured per pattern before pinning | R2.2, R6.15, R6.36, R7.20 |
| The route pool, verifiers | Pro-rata fees reward idle capital; quiet routes get no review | The pool pays stake only while it keeps checking one exact recipe; quiet pools can't pay for checks | Modelled: 895 routes against 710 open; capital's fee share 19.2% against 38.5%; checks cost 35% at 200,000 calls a day. Proved: Table D1 | R6.24–R6.29 |
| Backing forfeits, marks, commit and reveal, the vote | Backers of fraud should pay, but not for others' accidents or an empty wallet's spite | Stake that checked the entry, capped at {{fraud.backing_cap}}× the fraudster's bond; proofs committed first; a vote can only release | Proved: `backing_within_cap`, `zero_bond_burns_no_backer`, `first_commit_wins`, `vote_never_convicts`. Not simulated | R6.16, R6.31–R6.34 |
| Bounties as bounty stakes | Nothing pays for routes before buyers exist; a judge is a trust point and gets farmed | Any holder stakes bounty; the poster verifies by its own paid call, which names the report; part goes to the builder, the rest stays staked in the poster's name; no reserve pool | Proved: `Unb.bounty_self_dealing_loses`, `Unb.bounty_only_silence_burns` | R8 |
| No emissions | Issuance pays capital, not work | Nothing is minted; UNB reaches builders only for delivered routes | Proved: `UnbLaunch.lrun_total`. Demand for UNB unmodelled | R10.2 |
| The constitution | Whoever controls the rules can change them later | Permanent rules, no admin keys, exit by fork | Argument; immutability makes bugs cost a redeploy | R10.1–R10.17 |
| Money in the contract, picks in the client | Peers run old or modified clients | Money rules hold for every peer; picking what works is in each caller's interest | Argument; mixed versions not simulated | R5.21 |
| The node's own wallet, no sign-in; switch on to verify | Crypto before value deters people, and keys, identities and accounts are friction | The node joins on the Arc wallet its root key makes, holding USDC alone, with its ERC-8004 identity registered automatically and any spending key hidden; routes list and earn by default; switching the network off keeps it local; verifying is the one switch | Argument | §75, §86, R2.8 |
| No sponsor or faucet | A first-gas subsidy adds a sign-up step and a wait, and grants get farmed | Every write is paid by its writer in USDC, Arc's gas; an earner needs a few cents once; listing needs no gas | Audit: the sponsor saved a payer about $0.03 and added a wait | §76 |

**Table G1.** Design rationale. The docs page `docs/concepts/design-rationale.md` gives the same table for users.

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

*This paper describes a network that is not live yet, a token that is live, and values that may change. Nothing here is an offer of any token or a promise of any return.*
