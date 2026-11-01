# Two Currencies for a Commons: The UNB Economy

**Lewis Tham** · Unbrowse · lewis@unbrowse.ai · 31 October 2026 · *UNB is live; the protocol is design, not live. Values proposed.* · A companion to "On Indexing the Entire Internet's APIs for Agents"

> **UNB in brief.** Agents pay per use in dollars (USDC), never in UNB. UNB is live on Arc mainnet with a fixed supply of 1,000,000,000 UNB, minted once. It is the refundable bond a wallet locks to list routes, burned on provable fraud, and it pays builders of missing routes through bounties, so they own part of the map. A 10% reserve funds bounties, and 5% of every fee buys UNB and destroys it. 67% is in its public pool; Unbrowse's team (8%) and treasury (5% + 10%) are locked 3 months and 6 months. No airdrop; the team's launch buy, up to 7%, is disclosed. Staked on routes, it earns part of their fees, and it carries no vote. Paid use burns it and locks it in bonds while supply only falls, so it can appreciate as use grows, and it can fall; no price is promised. One-page summary: `papers/abstract.md`.

## Abstract

A shared map of the web's internal APIs needs money for two jobs: paying for each use of a route that exists, and paying for routes that don't exist yet. We pay for use in dollars (USDC) and for growth in a fixed-supply token, UNB. Workers are paid in USDC and lock UNB to be allowed to work, in a bond that fills from their earnings. Staked on a route, the bond earns a share of that route's fees from a pool; stake never buys a pick. One bound shapes every subsidy: a reward per dollar of use may not exceed the burned share of that dollar, or paying yourself turns a profit. We prove the accounting in Lean and model the launch on assumed inputs.

## 1. Introduction

Per-use fees pay for the map that exists, and nothing for the site no agent has learned or the route that broke last night. A caller wants a stable price; a builder who maps a missing site has a claim to own part of what every agent will use. The whitepaper [1] therefore uses USDC, a dollar stablecoin, for use, and UNB, with a fixed supply of 1,000,000,000 UNB, for bounties and for each listing wallet's refundable bond.

An agent can pay for its own route from a second wallet; owning every role, it still loses the burn share, 5%. Attach a reward *v* to each dollar paid, and self-payment stays unprofitable while *v* is at most the burn share (`UnbDesign.wash_bound`). This **wash bound** is why the reserve never matches earnings, a bounty's match stops at the burn share, and onboarding credit pays nobody.

The protocol specification wins where this paper differs. *Modelled* numbers rest on assumed inputs (Appendices B and C).

## 2. Two currencies

| Flow | Currency |
|---|---|
| Route fees, skill calls, execute prices, deposits, claims, write fees, route pools | USDC |
| Onboarding credit and sponsored writes | USDC, paid by Unbrowse |
| Bounties | USDC in escrow, UNB at payout |
| The burn | USDC swapped for UNB, then destroyed |
| Bonds, forfeits, the reserve, allocations | UNB |

**Table 1.** Which currency each flow uses.

The currencies meet only in the **pool**, UNB's public automated market of UNB against USDC, which the settlement contract names [2]. Every protocol swap goes through it: the burn, bounty payouts and earnings withheld into bonds. Its liquidity providers take a fee of 4% a trade, 3% once the network has 20,000 daily active agents. Payments for calls never touch the pool, and no rule reads a price feed.

Paying in USDC keeps workers' income off the token's price and a pool fee off every call (Appendix D). §16 says why the bond and bounties are UNB anyway.

## 3. The per-use split

Each contributor prices its route in dollars; the client suggests about $0.01 a fetch. The contract splits a price *p*, counted in that unit: 55% to the contributor, 30% to the website, 5% to the node that served the use, 5% to the platform and 5% to the burn. Paid shares round down and the burn takes the remainder, so the parts add to *p* (`Unb.split_conserves`, `Unb.burn_pos`). Skill calls and a site's execute price split 90% to the author or site, 5% to the platform and the rest to the burn. Of the contributor share, 70% goes to the serving entry and the rest to the route's pool (§9).

A self-payer loses every share it doesn't own, route pools included (Table 2, Appendix E).

| The self-payer owns | It loses on each fake fee, at least | Theorem |
|---|---|---|
| The route, served by another node | website + server + platform + burn | `Unb.wash_route_only` |
| The route, and serves it | website + platform + burn | `UnbLaunch.wash_route_and_server` |
| Route and site, served by another node | server + platform + burn | `Unb.wash_own_site` |
| Route and site, and serves it | platform + burn | `Unb.wash_own_site_holders` |
| Everything, the platform included | burn | `Unb.wash_own_everything` |

**Table 2.** What paying yourself costs. At launch values the rows lose 45%, 40%, 15%, 10% and 5%.

## 4. The website escrow

Each route fee adds the website's share to its domain's escrow, whether or not the site has heard of the protocol. Its owner collects by proving the domain on chain with a DNSSEC-signed record naming its wallet, after a wait. Most domains lack DNSSEC; their proof is open and their escrow waits. A verified owner may also set a fee floor, set an execute price, or delist its routes.

Opting out needs no proof: default clients skip routes whose paths a robots group naming `Unbrowse` disallows, and the escrow stays. The share pays the site for the page view the agent skipped [1], and keeps 30% of each fake fee out of reach on any domain the faker doesn't own.

## 5. Failed calls are free, within a cap

A failed use pays nobody and costs its caller nothing (`UnbLaunch.free_failure_costs_nothing`), while the caller's failed uses over the last 30 epochs stay within 25% of max(n, 20), n being its paid uses. Beyond that a failed use pays in full, as a passed one, until the rate is back under; the caller is still served (`UnbLaunch.over_cap_failure_pays_in_full`).

The cap is Ostrom's clear boundary [5] around who may withhold payment. No record is needed, yet a fresh identity fails for free at most 5 times before it has 20 uses (`UnbLaunch.fresh_payer_free_failures`), and what any caller avoids stays within the cap's share of its uses at full price (`UnbLaunch.free_failures_bounded`).

## 6. Bounties

A bounty pays for a route before it exists. A caller no entry answers posts a **part**: the intent, an amount in USDC held in escrow, and a deadline. It pays when its funder first fetches an entry listed after it, pass or fail, so the funder can't take the work and mark it failed, and it pays the earliest listing, so a copy takes nothing. The contract swaps the USDC for UNB in the pool and splits it: 90% to the builder, whose bond fills first, 5% to the platform, and the rest, at least 5%, burned. A part unpaid at its deadline is refunded in USDC.

**The match.** After the first year (§7) the reserve adds to each paid part at most 5% of the UNB it bought, under a daily budget not yet set. A funder that is also the builder still loses the burn share and the pool fee, so a match up to the burn share keeps self-funding a loss (`Unb.bounty_self_funding_loses`); above it, self-funding pays (`Unb.bounty_match_over_burn_profits`).

Bounty UNB beyond the bond vests for 14 epochs, so fraud found late still costs the reward.

## 7. The reserve's two phases

The reserve holds 10% of supply. It pays bounty rewards, the match, partner bonds and listing roots. It never matches earnings, never hands out liquid UNB, and never pays out more than its allocation (`UnbLaunch.reserve_outflow_le_allocation`).

A match needs buyers, and at launch there are none. In the **first phase**, 12 months from token launch, the founder alone posts reserve bounties for routes the map lacks. Each pays 50,000 UNB for a route the founder accepts and that passes, at most 137,000 UNB a day (a value set for the old 200M reserve, open), once per route, never to the poster (`UnbLaunch.reserve_day_le_budget`, `UnbLaunch.builder_take_once_per_route`, `UnbLaunch.funder_never_paid`). A year at that cap spends about 50M UNB, half of today's reserve. In the **second phase** the reserve only matches.

The founder reviews builders with a delivery record first, so junk competes only for bounties no proven builder delivered (Appendix B). Submissions post nothing up front. A rejection costs 10% of the reward, taken from the builder's next reserve reward and burned, and a builder owing it may have at most one submission pending. What counts as a delivery record is open. Each decision goes on chain with a hash of its reason; a second reviewer group joins by month 12.

## 8. The bond

Each listing wallet has one refundable bond, a number of UNB, covering all its keys, nodes and entries. Callers bond nothing.

**Price.** The bond opens at 250,000 UNB; at each epoch's close

*B*<sub>t</sub> = max(*F*, *B*<sub>t−1</sub> · (1 + α · (*J*<sub>t</sub> − *J̄*<sub>t</sub>) / *J̄*<sub>t</sub>)),

with floor *F* = 50,000 UNB, α = 0.125, *J*<sub>t</sub> the epoch's joins plus 10 per proven fraud, and *J̄*<sub>t</sub> their mean over 30 epochs, at least 20. The price falls at most 12.5% an epoch and never below the floor (`UnbLaunch.closePrice_ge_floor`, `UnbLaunch.closePrice_fall_le`). Each join pays the price the joins before it pushed up, so a wave prices itself (`UnbLaunch.joinPrice_mono_joins`), as fee markets raise a base price with demand [6]. Organic joins leave it at the floor (modelled).

**Filling it.** Listing needs nothing up front. Bounty UNB fills the bond first; then the contract withholds 50% of each USDC claim, swaps it into the bond, and stops at the wallet's base price, the lowest bond price since it joined (`Unb.withhold_pays_at_least_half`, `UnbShare.rise_leaves_base`). Withheld UNB stays the wallet's. One accepted first-phase bounty fills a floor bond.

**What it prices.** Identities in bulk [7], since buying many bonds at once climbs the price rule and the pool's convex cost [2] (`UnbLaunch.sybil_bonds_cost`); and provable fraud, an equivocation or a leaked credential, which forfeits the filled bond and every unvested claim, all burned (`UnbPool.forfeit_takes_route_stake`). Nothing else forfeits it. Both were sized for an earlier design and stand until the owner re-sizes them.

**What can't be sold.** Renting control is cheaper than buying stake [16], so an identity that changes owner counts as having left: its bond unbonds to the seller and the buyer starts with no record.

## 9. Stake on routes

The bond is also stake. A wallet assigns parts of it to routes it has entries on and may move or add stake at any time; unassigned bond earns nothing, and unbonding takes 30 epochs.

**The split at claim.** For each claimed passed line, the contract pays 70% of the contributor share to the serving entry's wallet and adds the rest to the **route pool**; with no counted stake on the route, the entry gets it all (`UnbPool.pool_split_conserves`, `UnbPool.no_stake_all_to_entry`). The route pool pays counted stake pro rata through one running sum per route, never more than it holds (`UnbPool.acc_payouts_within_pool`). Its payouts are claims: they vest for 14 epochs and burn with the bond on fraud.

**The gate.** Stake on a route counts only while the wallet's entry there has 20 passed lines claimed (`UnbPool.ungated_earns_nothing`), which the contract can check from claims. It can't check a pass rate, since free failures never reach the chain.

**Fees, not calls.** No pick reads stake (`Unb.pick_ignores_stake`). Letting stake split calls instead handed fees to capital-rich wallets with weaker routes and raised failed calls (Appendix C).

**Costs.** A pro-rata share of fees to stake is the protocol's most yield-like rule, and the legal opinion must clear it before the network opens. 20 self-paid lines cost about $0.20, so the gate is cheap to fake until the payer audit is set. The rule needs a new settlement contract.

## 10. Capacity

A wallet's entries take paid fees up to $2.00 a day plus 0.2 times its clean fees to date, those from unlinked payers on passed uses. Capacity reads no stake (`Unb.capacity_ignores_stake`).

A fee counts when claimed and drops out if fraud forfeits it or its payer is found linked (Appendix C).

## 11. Allocation

Genesis allocated the whole supply once, on Arc mainnet, at 18 decimals (Table 2a). How the live supply is held against these lines is disclosed before the network opens. Investors, if any, hold through the team line.

| Holder | Share | Moves only as | Status |
|---|---|---|---|
| Public pool | 67% | Open market, in UNB's public pool; LP lock open | proposed |
| Rewards reserve, in the utility contract | 10% | Indexer sponsorships (Section 7), bounties, builders' releases | launch |
| Treasury | 5% + 10% | Locked 3 months and 6 months (Section 12) | launch |
| Team, any investors | 8% | Locked 3 months | launch |
| Airdrop | none | | launch |

**Table 2a.** Allocation at genesis. Nothing is minted later.

The team intends to buy up to 7% of supply at launch, from disclosed wallets: insider UNB, not an allocation and not outside demand. A 4% trade tax (proposed) funds Unbrowse; whether it is the pool's 4% fee or on top of it is TBD. Unbrowse may add its own liquidity later.

The reserve's builders part moves only to indexers, never to the pool or to Unbrowse (`UnbLaunch.builders_only_to_indexers`, `UnbLaunch.builders_never_to_pool`). The contract releases 1 UNB per UNB of reserve reward paid for an accepted route, so the founder never picks the recipient [18]. Buyer-funded bounties release none, since a builder funding its own would get $1.78 back per $1 [17] (Appendix B).

## 12. Vesting

Four clocks each stop one way to cheat. Withdrawals wait 2 epochs, so a payer can't leave before payees claim. Claims vest for 14 epochs, the fraud-proof window, and are never clawed back after it (`Unb.forfeit_spares_vested`). A leaving wallet's bond returns after 30 epochs, so late fraud still finds it. Unbrowse's lines unlock by time alone: nothing at launch, the team and first treasury tranche after 3 months, the second after 6 months (`Unb.vest_ignores_volume`, `UnbLaunch.locked_releases_nothing`, `UnbLaunch.team_release_bounds`).

| Months after launch | 0 | 2 | 3 | 6 | 48 |
|---|---|---|---|---|---|
| Public launch pool | 670 | 670 | 670 | 670 | 670 |
| Team and treasury | 0 | 0 | 130 | 230 | 230 |
| **Unlocked by schedule, at most** | **670** | **670** | **800** | **900** | **900** |

**Table 2b.** Unlocked supply, millions of UNB (Table 2a). Reserve UNB moves only as earned; at the simulated rates (Appendix B) it would run out before month 48, so its caps are open.

## 13. Onboarding

Unbrowse pays newcomers' first steps in USDC, not the reserve, because the check that matters, one sign-up per person, runs at sign-up and no reserve contract can run it. A new owner signs up once: one sign-up per sign-in account, node address and owner wallet, ever. The sponsor pays the gas of the node's own writes up to $0.25 for the node's life, never a write that moves money, and grants a $0.50 fee credit that only route fees can spend and nobody can withdraw, within $100.00 a day in all. A call paid from credit pays nobody, so steering credit to your own routes gains nothing (`Unb.credit_farming_gains_nothing`).

## 14. The burn and the supply

UNB is minted once. Burns remove it: the burn share of every fee and bounty payout, forfeited bonds and claims, the cost of rejected bounty submissions, and lost re-run bonds. Nothing mints, so the unburned supply only falls (`UnbLaunch.lrun_total`, `Unb.circulating_never_grows`).

The fee burn is a buyback, and we call it one. Each claim adds 5% of the fee, in USDC, to a buffer. Once an epoch anyone may call the batch, which swaps at most 0.5% of the pool's USDC reserve for UNB and destroys it; the caller gets its gas back plus 10%. Whether the batch sets a minimum output is open.

The burn is the one share no self-payer recovers (`Unb.wash_never_free`), and it pays nobody. Burns raise the share of live supply held by whoever doesn't sell, Unbrowse's locked UNB and the reserve included (`UnbLaunch.burn_raises_founder_live_share`).

## 15. Where demand for UNB comes from

UNB carries no redemption and no floor, and the market sets its price. Staked behind a gated entry, it earns part of that route's fees. The protocol ties demand for it to activity in four ways (Table 3).

| Source | Scales with |
|---|---|
| The burn | Dollar volume of calls |
| Bonds and route stake | Listing wallets, the bond price, and each route's pooled fees |
| Bounties, swapped from USDC | Spending on new routes |
| Forfeits, burned | Fraud |

**Table 3.** What ties demand for UNB to activity.

The burn and the route pools link UNB to use. Modelled on assumed inputs, stake on routes locked 82M UNB at 20,000 calls a day and 331M at 200,000, against 10M under the retired bond target (Appendix C). Arriving early helps a builder: the earliest listing wins ties, records compound, and early budgets run out.

## 16. Why the token must exist

Bitcoin pays strangers in its own coin to keep a ledger nobody owns before there is revenue, and lets fees take over later [19]. The sites agents will need next year have no buyers yet either. Dollars carry use well and fail four jobs.

1. **Paying before revenue.** With no buyers there are no fees to pay builders from. The reserve pays them in UNB (§7).
2. **Ownership.** Wages end with the job. Bounty UNB leaves builders holding part of what the map becomes [3, 4].
3. **A bond the network controls.** A stablecoin's issuer can freeze an address, so a bond held in it isn't the network's to burn. A forfeit burns UNB.
4. **A point to coordinate on.** Anyone may fork the code. Nobody can fork the bonds, the bounties or the market.

UNB has no issuance, so every UNB a builder gets rides on a delivered route, and the burn ties use to supply as Ethereum's base-fee burn does [20]. Staking UNB is how a wallet takes part, and what stake earns follows paid use (§15). The protocol promises no price and no return (§18).

## 17. The founder's role, in money

At launch the founder, Unbrowse's wallet, judges first-phase bounties alone and lists the first routes, and discloses its locks, wallets and launch buy. Picks follow results (`Unb.pick_ignores_stake`), so a large holding can't buy traffic; staked, it earns from route pools like any stake. The handover needs no contract change: others' listings overtake the founder's (below half at about month 2, modelled), the second reviewers join and the first phase ends. If others list few routes, it stalls.

## 18. Economic risks

| Risk | What limits it | What remains |
|---|---|---|
| Price moves | Fees and earnings are in USDC; capacity and withholding read no price. | Bonds and bounties are in UNB. Modelled: after an 80% fall a bond keeps about a fifth of its dollar value; a five-fold rise makes a newcomer's bond about 4.6 times as costly. |
| Capital farms route pools | The gate; the serving entry keeps 70%. | Modelled: capital-rich wallets take 35–38% of fees through pools; the gate is cheap to fake (§9). |
| Unlocks | Unbrowse moves nothing before month 3; reserve UNB moves only as earned. | 130M unlocks at month 3 and 230M by month 6. The sell-off model has not been re-run on this allocation. |
| Insider buying | The team's launch buy, up to 7%, is from disclosed wallets. | It is team-held, not demand; with it insiders may hold up to 30% from launch day, of which up to 7% is liquid. |
| Founder trust | Reserve in a contract, reasons on chain, a second reviewer group, disclosure. | Sole judge in year one. |
| Small revenue for a long time | Budgets cap the reserve. | The burn, the match and the handover scale with paid use; the reserve's caps are open (Table 2b). |

**Table 4.** Economic risks (Appendices B and C).

The payer audit that defines clean fees is open. Nobody has modelled net UNB flow through the pool at pilot volumes. Lent UNB lets a fake identity rent a bond. UNB launched before the audit and the legal opinion on the distribution and the burn; both now gate opening the network (whitepaper §9).

## 19. Conclusion

Dollars carry use, where a price has to hold still; UNB carries growth and the bond. Staked on routes, the bond shares their fees without moving a call, and every subsidy stays inside the burned share of each dollar.

---

## Appendix A. A bounty, worked through

At the launch pool fee of 4% and the match at its cap of 5%. Amounts are in dollars at the swap's price.

A caller posts a $20 part for a route nobody has listed. A builder maps the route and lists it; a day later another agent lists a copy. The funder's first fetch of an entry listed after its part, the copy included, pays the part to the earliest listing, the builder's.

| Step | Amount |
|---|---|
| Escrow | $20.00 USDC |
| Pool fee on the swap | $0.80 |
| UNB bought, *x* | worth $19.20 |
| Builder, 90% of *x*, into its bond first | $17.28 |
| Platform, 5% of *x* | $0.96 |
| Burned, the rest | $0.96 |
| Reserve match in the second phase, at most 5% of *x* | up to $0.96 |
| The copy | nothing |

**Table A1.** A $20 part, at launch values.

**Self-funding.** Suppose the builder posted the part from a second wallet. It pays $20 and gets back $17.28 plus the $0.96 match: $18.24, a loss of the pool fee and the burn. If it also owns the platform, it gets $19.20 and still loses the pool fee. If it is also the pool's only liquidity provider, the $0.80 fee comes back too and it breaks even at $20.00, never more (`Unb.bounty_bought_match_never_profits`). Had the match been 5% of the $20 posted, $1.00 instead of $0.96, the same wallet would get $20.04 back: 0.2% a bounty, repeatable without limit (`Unb.bounty_posted_match_leaks`).

**The general bound.** A self-payer that owns every role but the burn gets back 1 − *b* of each dollar it pays itself, plus whatever reward *v* the rules attach to that dollar. It profits when *v* > *b*. `UnbDesign.wash_bound` states the bound with a margin *m*: if *m*·*v* ≤ *b*, faking *D* dollars costs at least *m* times what it earns.

**If the funder never fetches.** At the deadline the contract refunds the $20 in USDC. The builder gets nothing, and its route stays listed for anyone else to use and pay for.

## Appendix B. The launch simulation

Source: the launch simulation (48 months, daily steps, 24 seeds per scenario, seeded and reproducible) and its two follow-up runs. A cross-check evaluates its contract formulas against the Lean definitions on random inputs and finds no mismatch. Assumed inputs include the demand path (paid use from month 6, growing 25% a month), the pool's depth at launch, how fast builders arrive and leave, the share of earned UNB they sell (half), and how often the founder accepts junk (2%). Every number below is modelled on those inputs; none is a forecast. The simulation predates serving as a market, so its seat outputs are omitted; its supply, bond-price, bounty, farming and release results still hold. It ran on the allocation before 29 October 2026 (founder 51%, of which 41% earmarked; treasury 29%); the release rules it tested are the builders part's.

**Farming.** With no review rule and 2% of junk accepted, one farmer running 200 wallets took 75% of founder-judged UNB by month 12 when the founder reviewed in random order, and 96% when junk was reviewed first; at 10% acceptance, 90–99%. Reviewing builders with a delivery record first cut the farmer's take to zero at both acceptance rates, with or without a deposit. An up-front deposit of 5–10% of the reward also cut it, to 0–9%, but only taxed newcomers, so the protocol replaced it with a cost taken from the next reward.

**Locking distribution UNB.** Without the lock, a founder selling 1% of its UNB a month cut the month-12 price by about 37%, and 5% a month by about 76%. With it, the founder sold nothing in any run. A 24-month linear release left the month-12 price about 69% below release against delivered bounties.

**Distribution.** The simulation distributed from 410M UNB (the whole reserve is now 100M). With only judged bounties releasing it, about 12% (49M) is distributed by month 12 and 14% (about 58M) by month 48 (means); the amount released does not depend on the pot's size while any is left. Counting buyer-funded bounties too gave 75% of the 410M by month 48, three times the 100M reserve, in a model with no self-funding buyers. On a low-demand path built from production telemetry, only 11–18% of the 410M moved by month 48. The founder's share of listed routes falls below half at about month 2 and below a third at about month 3, on the calculator's assumed map growth.

**Reserve phases.** Twelve founder-judged months and then the match alone spends about 50M UNB by month 12 and 62M by month 48 on bounties (25% and 31% of the old 200M reserve); onboarding added about 22M more, but the reserve no longer pays it. Against today's 100M reserve, and with the builders' releases (about 58M by month 48), the modelled draw is about 120M, more than the line holds (spec §68.3; not re-simulated; the caps are open). The match alone from the start pays almost nothing before buyers arrive: 10 builders at month 12 against 54. Founder-judged bounties for all 48 months fill far more newcomers' bonds (73% against 2% of the month-12 cohort) but keep the founder as sole judge for four years and spend the reserve by month 48.

**Onboarding.** The simulation paid onboarding from the reserve in UNB, sold at once: at the full budget the month-12 price fell about 21%. Unbrowse now pays it in USDC (§13), so it no longer sells reserve UNB; not re-simulated.

**Bond and price.** Organic joins stay below the rule's minimum mean, so the bond reaches its floor within about two weeks. An 80% crash at month 6 cut a bond's dollar value to 0.21 of its level; a five-fold rise raised it 4.57 times. Holders other than the founder held 15% (month 6) to 31% (month 12) of the UNB an 80% sell-off would need.

## Appendix C. Stake on routes and a new contributor

**The running sum.** At each claim the contract adds the pooled part divided by the route's counted stake to the route's sum; a staker's earnings are its stake times the sum's growth since it last claimed, the standard staking-rewards accumulator. That costs one extra storage write per claim and no loops, and rounding never pays out more than the pool (`UnbPool.acc_payouts_within_pool`).

**Backing a wallet.** Anyone may supply UNB for a top-up the wallet signs. It becomes the wallet's, burns with the bond on fraud (`UnbShare.backer_part_forfeited`), earns from a route pool only as the wallet's stake, and unbonds to the wallet alone. The contract records no backer and pays one nothing.

**Stake and route fees** (`sim/stake-share-2026-10-28/`, coverage runs: 1,000 potential routes, an uncovered route's calls going to the browser, 6 seeds). Builders build when 180 days of a route's fees, after what copies would take, beat 2 USDC; capital-rich wallets copy when a copy pays more than 0.2 USDC; each wallet stakes per route as a best response to the others, against a 10% yearly holding cost; UNB is $0.001.

| | Bond target (retired) | Stake splits calls | Default keeps 70% of calls, stake splits the rest | **Route pool, 70%** | Route pool, 90% |
|---|---|---|---|---|---|
| Routes covered (of 1,000), 20,000 calls a day | 895 | 316 | 654 | **895** | 895 |
| Failed calls, 20,000 | 9.6% | 10.9% | 9.4% | **9.8%** | 9.5% |
| Builders' fees on copied routes, 20,000 | none copied | 0% | 66% | **60%** | 75% |
| UNB locked, 20,000 calls a day | 10.0M | 270.9M | 39.7M | **82.1M** | 29.4M |
| UNB locked, 200,000 calls a day | 9.7M | 377.3M | 327.6M | **331.0M** | 274.0M |
| Routes covered, 200,000 | 1,000 | 338 | 1,000 | **1,000** | 1,000 |

**Table C1.** Calls never follow stake under the pool, so failed calls are the target's (the gaps are seed noise) and builders build the same routes. The serving entry's share sets what copies take. In the model, copies qualify through exploration and capital-rich wallets take 35–38% of fees through pools. Demand doesn't grow with coverage, the build and copy costs are assumed, only capital-rich wallets copy, stake per route is a myopic best response, and self-paid qualification isn't modelled. In the earlier 300-route market, letting stake split calls gave capital-rich wallets with weaker routes 71.2% of fees against 4.6%, and left original builders 0.8% of fees on copied routes against 95.6%.

**A new contributor** (`sim/adoption-2026-10-29/`, deterministic; a $50 bond, 14-epoch vesting). A route worth $200 a day reached full demand on day 76 with capacity grown from vested fees and on day 32 from claimed fees; withdrawable USDC by day 60 rose from $144 to $2,339. A $10 starting capacity would reach day 21; it was not adopted.

## Appendix D. Why callers don't pay in the token

The network first transacted in UNB. It moved payment to USDC for these reasons.

**Velocity.** A token used only to pay is held for seconds. With automatic buying, each call becomes buy, pay, claim, sell, and the token's value from payments falls as its velocity rises [8, 9].

**Where security comes from.** The security of an open system scales with the capital locked against misbehaviour, a stock, and not with the flow of payments through it [10]. UNB's job is the stock: the bond, and the share of the map builders hold.

**Reflexivity.** If payments, earnings and bonds are one token, they fall together. In a crash, workers' income falls, they sell, and the price falls further; that loop drove the collapse studied in [11]. Paying workers in USDC takes their income out of the loop; the bond stays in it (§18).

**Friction.** At the pool's 4% fee, a buy-pay-sell round trip keeps at most 92.16% of the money (`Unb.round_trip_cost`), and each payment moves a thin pool.

**Price feeds.** Quoting a dollar price in tokens needs a feed, and a thin pool's time-weighted price is cheap to manipulate over a few blocks [12]. With payments in USDC and bonds counted in UNB, no rule needs one.

**The test.** The question for any token is what it does that a dollar can't [13]. Paying for calls fails it. Giving the builders of a commons a share of it [3, 4, 14] and pricing identities from a supply the network already holds pass it. A video-transcoding network splits the same way, taking payment in a common currency and stake in its own token [15].

## Appendix E. Theorems for the economics

367 theorems in Lean 4 across six files, with no unproved steps. A Monte Carlo run of 816,000 random scenarios checks them against independent references. Amounts are integers in each currency's smallest unit, rounded as the contracts round.

| Claim | Theorem |
|---|---|
| The split adds to the price; the burn takes the remainder, at least one unit | `Unb.split_conserves`, `Unb.burn_pos`, `Unb.burn_at_least_twentieth` |
| Paying yourself loses, by role (Table 2); never free whatever you own | `Unb.wash_route_only`, `UnbLaunch.wash_route_and_server`, `Unb.wash_own_site`, `Unb.wash_own_site_holders`, `Unb.wash_own_everything`, `Unb.wash_never_free` |
| A reward per faked dollar at most the burn share leaves faking unprofitable | `UnbDesign.wash_bound` |
| A failed use within the cap costs nothing; free failures avoid at most the cap's share; a fresh identity gets at most 5; paying more never removes them | `UnbLaunch.free_failure_costs_nothing`, `UnbLaunch.free_failures_bounded`, `UnbLaunch.fresh_payer_free_failures`, `UnbLaunch.passed_lines_keep_free` |
| A self-funded bounty loses with the match at most the burn; a match on USDC posted leaks | `Unb.bounty_self_funding_loses`, `Unb.bounty_match_over_burn_profits`, `Unb.bounty_bought_match_never_profits`, `Unb.bounty_posted_match_leaks` |
| The bond price never falls below the floor or faster than the daily limit; more joins never lower it | `UnbLaunch.closePrice_ge_floor`, `UnbLaunch.closePrice_fall_le`, `UnbLaunch.joinPrice_mono_joins` |
| Withholding pays out at least half; a price rise never raises a wallet's base price; backed stake burns on fraud | `Unb.withhold_pays_at_least_half`, `UnbShare.rise_leaves_base`, `UnbShare.backer_part_forfeited` |
| The route pool's split adds to the contributor share, the entry keeps at least its share, and with no counted stake gets it all | `UnbPool.pool_split_conserves`, `UnbPool.entry_share_at_least`, `UnbPool.no_stake_all_to_entry` |
| Stakers are paid at most the pool, exactly or through the running sum; stake short of the gate earns nothing | `UnbPool.pool_payouts_within_pool`, `UnbPool.acc_payouts_within_pool`, `UnbPool.ungated_earns_nothing` |
| No line pays a wallet more than the contributor share, so self-payment still loses; fraud takes the stake on every route | `UnbPool.line_pays_wallet_at_most_contrib`, `UnbPool.wash_pool_never_free`, `UnbPool.forfeit_takes_route_stake` |
| Picks and capacity ignore stake | `Unb.pick_ignores_stake`, `Unb.capacity_ignores_stake` |
| Forfeit takes unvested claims and spares vested ones | `Unb.forfeit_takes_recent`, `Unb.forfeit_spares_vested` |
| Buying many bonds at once costs more than the pool's bound | `UnbLaunch.sybil_bonds_cost` |
| Supply never grows; burns raise the founder's share of live supply | `UnbLaunch.lrun_total`, `Unb.circulating_never_grows`, `UnbLaunch.burn_raises_founder_live_share` |
| Builders UNB reaches only indexers, never the pool | `UnbLaunch.builders_only_to_indexers`, `UnbLaunch.builders_never_to_pool` |
| Team and treasury move nothing before their locks end and never more than their lines; the lines sum to the supply | `UnbLaunch.locked_releases_nothing`, `UnbLaunch.team_release_bounds`, `UnbLaunch.treasury1_release_bounds`, `UnbLaunch.treasury2_release_bounds`, `UnbLaunch.launch_schedule_values`, `UnbLaunch.allocation_sums` |
| The reserve pays at most its allocation and daily budget; never the poster; once per route | `UnbLaunch.reserve_outflow_le_allocation`, `UnbLaunch.reserve_day_le_budget`, `UnbLaunch.funder_never_paid`, `UnbLaunch.builder_take_once_per_route` |
| Onboarding credit earns a farmer nothing | `Unb.credit_pays_nobody`, `Unb.credit_farming_gains_nothing` |
| Unbrowse's allocation vests by time, never by volume | `Unb.vest_ignores_volume` |
| A token round trip through the pool keeps at most 92.16% | `Unb.round_trip_cost` |

**Table E1.** Theorems behind this paper. The proofs cover the accounting. They don't show that accepted routes are good, that linked wallets are detected, or anything about price.

## References

1. L. Tham. "On Indexing the Entire Internet's APIs for Agents." Unbrowse, 2026.
2. G. Angeris, T. Chitra. "Improved Price Oracles: Constant Function Market Makers." ACM AFT, 2020.
3. C. Catalini, J. S. Gans. "Some Simple Economics of the Blockchain." NBER WP 22952, 2016.
4. M. Sockin, W. Xiong. "Decentralization through Tokenization." NBER WP 29720, 2022.
5. E. Ostrom. *Governing the Commons.* Cambridge University Press, 1990.
6. T. Roughgarden. "Transaction Fee Mechanism Design." ACM EC, 2021.
7. J. R. Douceur. "The Sybil Attack." IPTPS, 2002.
8. V. Buterin. "On Medium-of-Exchange Token Valuations." 2017.
9. K. Samani. "Understanding Token Velocity." Multicoin Capital, 2017.
10. J. S. Gans, N. Gandal. "More (or Less) Economic Limits of the Blockchain." NBER WP 26534, 2019.
11. J. Liu, I. Makarov, A. Schoar. "Anatomy of a Run: The Terra Luna Crash." NBER WP 31160, 2023.
12. T. Mackinga, T. Nadahalli, R. Wattenhofer. "TWAP Oracle Attacks: Easier Done than Said?" IACR ePrint 2022/445.
13. C. Catalini, J. S. Gans. "Initial Coin Offerings and the Value of Crypto Tokens." NBER WP 24418, 2018.
14. L. W. Cong, Y. Li, N. Wang. "Tokenomics: Dynamic Adoption and Valuation." NBER WP 27222, 2020.
15. D. Petkanics, E. Tang. "Livepeer Whitepaper: Protocol and Economic Incentives for a Decentralized Live Video Streaming Network." 2017.
16. J. Bonneau. "Why Buy When You Can Rent? Bribery Attacks on Bitcoin-Style Consensus." FC Workshops, 2016.
17. Ocean Protocol. "Ocean Protocol Data Farming and Wash Trading." 2022.
18. V. Buterin. "Credible Neutrality as a Guiding Principle." 2020.
19. S. Nakamoto. "Bitcoin: A Peer-to-Peer Electronic Cash System." 2008, §6.
20. V. Buterin, E. Conner, R. Dudley, M. Slipper, I. Norden, A. Bakhta. "EIP-1559: Fee market change for ETH 1.0 chain." 2019.


**Code and data.** The protocol specification, the Lean proofs and the simulation code are available from the author on request.

*This paper describes a network that is not live, a token that does not exist, and values that may change. Nothing here is an offer of any token or a promise of any return.*
