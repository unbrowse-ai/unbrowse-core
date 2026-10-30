# Two Currencies for a Commons: The UNB Economy

**Lewis Tham** · Unbrowse · lewis@unbrowse.ai · 29 October 2026 · *Design, not live. Values proposed.* · A companion to "On Indexing the Entire Internet's APIs for Agents"

> **UNB in brief.** Agents pay per use in dollars (USDC), never in UNB. UNB has a fixed supply of 1,000,000,000 UNB, minted once. It is the refundable bond a wallet locks to list routes, burned on provable fraud, and it pays builders of missing routes through bounties, so they own part of the map. A 10% reserve funds bounties and onboarding, and 5% of every fee buys UNB and destroys it. 67% goes to the open market at launch; Unbrowse's team (8%) and treasury (5% + 10%) are locked 3 months and 6 months. No airdrop; the team's launch buy, up to 7%, is disclosed. UNB is held to stake and carries no vote. Paid use burns it and locks it in bonds while supply only falls, so it can appreciate as use grows, and it can fall; no price is promised. One-page summary: `papers/abstract.md`.

## Abstract

A shared map of the web's internal APIs needs money for two jobs: paying for each use of a route that exists, and paying for routes that don't exist yet. We pay for use in dollars (USDC) and for growth in a fixed-supply token, UNB. Workers are paid in USDC and lock UNB to be allowed to work, in a bond that fills from their earnings and grows with the share of fees they earn; stake never buys a pick. One bound shapes every subsidy: a reward per dollar of use may not exceed the burned share of that dollar, or paying yourself turns a profit. We prove the accounting in Lean and model the launch on assumed inputs.

## 1. Introduction

A route that works earns its author a share of every fetch, so per-use fees pay for the map that exists. They pay nothing for the site no agent has learned or the route that broke last night. A caller wants a stable price; a builder who maps a missing site has a claim to own part of what every agent will use. The whitepaper [1] therefore uses USDC, a dollar stablecoin, for use, and UNB, with a fixed supply of 1,000,000,000 UNB, for bounties and for each listing wallet's refundable bond.

Any agent can pay for its own route from a second wallet, and a self-payer that owns every role still loses the burn share, 5%. Attach a reward worth *v* to each dollar paid, and self-payment stays unprofitable while *v* is at most the burn share (`UnbDesign.wash_bound`). This **wash bound** is why the reserve never matches earnings, a bounty's match stops at the burn share, and trial credits pay nobody.

The pilot tunes the values; the protocol specification wins where this paper differs. *Modelled* numbers rest on assumed inputs (Appendices B and C). Sections 2 to 5 cover who pays; 6 to 10 bounties and the bond; 11 to 13 allocation and vesting; 14 to 16 value and why the token exists; 17 and 18 the founder and the risks.

## 2. Two currencies

| Flow | Currency |
|---|---|
| Route fees, skill calls, execute prices, deposits, claims, write fees | USDC |
| Trial credits and sponsored writes | USDC, budgeted in UNB |
| Bounties | USDC in escrow, UNB at payout |
| The burn | USDC swapped for UNB, then destroyed |
| Bonds, forfeits, the reserve, allocations | UNB |

**Table 1.** Which currency each flow uses.

The currencies meet only in the **pool**, one automated market maker of UNB against USDC named in the settlement contract [2]. Every protocol swap goes through it: the burn, bounty payouts, earnings withheld into bonds, and the reserve's onboarding sales. Its liquidity providers take a fee of 4% a trade, 3% once the network has 20,000 daily active agents. Payments for calls never touch it, and no rule reads a price feed.

Paying in USDC keeps workers' income off the token's price and a pool fee off every call (Appendix D). A dollar bond would deter fraud as well and keep its value in a crash; §16 says why the bond and bounties are UNB anyway.

## 3. The per-use split

Each contributor prices its route in dollars; the client suggests about $0.01 a fetch. The contract splits a price *p*, counted in that unit: 55% to the contributor, 30% to the website, 5% to the node that served the use, 5% to the platform and 5% to the burn. It rounds each paid share down and gives the burn the remainder, so the parts add to *p* and any positive price burns at least one unit (`Unb.split_conserves`, `Unb.burn_pos`). Skill calls and a site's execute price split 90% to the author or site, 5% to the platform and the rest to the burn.

A self-payer loses every share it doesn't own (Table 2).

| The self-payer owns | It loses on each fake fee, at least | Theorem |
|---|---|---|
| The route, served by another node | website + server + platform + burn | `Unb.wash_route_only` |
| The route, and serves it | website + platform + burn | `UnbLaunch.wash_route_and_server` |
| Route and site, served by another node | server + platform + burn | `Unb.wash_own_site` |
| Route and site, and serves it | platform + burn | `Unb.wash_own_site_holders` |
| Everything, the platform included | burn | `Unb.wash_own_everything` |

**Table 2.** What paying yourself costs. At launch values the rows lose 45%, 40%, 15%, 10% and 5%.

## 4. The website escrow

Each route fee adds the website's share to its domain's escrow, whether or not the site has heard of the protocol. The site needs no bond. Its owner collects by proving control of the domain on chain with a DNSSEC-signed record naming its wallet; after a waiting period the contract releases the escrow. Most domains lack DNSSEC and their proof is open, so their escrow waits. A verified owner may also set a fee floor, set an execute price, or delist its routes.

Opting out needs no proof: default clients skip routes whose paths a robots group naming `Unbrowse` disallows, and the escrow stays. The share pays the site for the page view the agent skipped [1], and keeps 30% of each fake fee out of reach on any domain the faker doesn't own.

## 5. The refund right

A new caller pays for each fetch, pass or fail. It earns the **refund right** with a record over the last 30 epochs: at least 20 paid uses on at least 3 sites, a first use at least 2 epochs back, and failures on at most 25% of its uses. With the right, a failed use costs only the serving share, 5%, which the contract burns, so nobody is paid for a failure (`UnbLaunch.failed_line_pays_nobody`).

The right is Ostrom's clear boundary [5] around who may withhold payment. Earning it costs real fees paid to other wallets on several sites, and what a holder avoids stays within the cap's share of what it paid (`Unb.refund_avoidance_bounded`). Over the cap, a caller pays on fetch again.

## 6. Bounties

A bounty pays for a route before it exists. A caller whose request no entry answers posts a **part**: the intent, an amount in USDC held in escrow, and a deadline. It pays when its funder first fetches an entry listed after it, pass or fail, so the funder can't take the work and mark it failed, and it pays the earliest listing, so a copy takes nothing. The contract swaps the USDC for UNB in the pool and splits it: 90% to the builder, whose bond fills first, 5% to the platform, and the rest, at least 5%, burned. A part unpaid at its deadline is refunded in USDC.

**The match.** After the first year (§7) the reserve adds to each paid part at most 5% of the UNB it bought, under a daily budget not yet set. A funder that is also the builder, and even the platform, still loses the burn share and the pool fee, so a match up to the burn share keeps self-funding a loss (`Unb.bounty_self_funding_loses`); anything above it pays (`Unb.bounty_match_over_burn_profits`).

Bounty UNB beyond the bond vests for 14 epochs, so fraud found late still costs the reward.

## 7. The reserve's two phases

The reserve holds 10% of supply. It pays bounty rewards, the match, onboarding, partner bonds and listing roots. It never matches earnings, never hands out liquid UNB, and never pays out more than its allocation (`UnbLaunch.reserve_outflow_le_allocation`).

A match needs buyers, and at launch there are none. In the **first phase**, 12 months from token launch, the founder alone posts reserve bounties for routes the map lacks. Each pays 50,000 UNB for a route the founder accepts and that passes, at most 137,000 UNB a day, once per route, never to the poster (`UnbLaunch.reserve_day_le_budget`, `UnbLaunch.builder_take_once_per_route`, `UnbLaunch.funder_never_paid`). A year of it is about a quarter of the reserve. In the **second phase** the reserve only matches.

The founder reviews builders with a delivery record first, so junk competes only for bounties no proven builder delivered; without that rule one farmer with 200 wallets took most of the founder-judged UNB (modelled, Appendix B). Submissions post nothing up front. A rejection costs 10% of the reward, taken from the builder's next reserve reward and burned, and a builder owing it may have at most one submission pending. What counts as a delivery record is open. Each decision goes on chain with a hash of its reason; a second reviewer group joins by month 12.

## 8. The bond

Each listing wallet has one refundable bond, a number of UNB, covering all its keys, nodes and entries. Callers bond nothing.

**Price.** The bond opens at 250,000 UNB. At each epoch's close

*B*<sub>t</sub> = max(*F*, *B*<sub>t−1</sub> · (1 + α · (*J*<sub>t</sub> − *J̄*<sub>t</sub>) / *J̄*<sub>t</sub>)),

with floor *F* = 50,000 UNB, α = 0.125, *J*<sub>t</sub> the epoch's joins plus 10 per proven fraud, and *J̄*<sub>t</sub> their mean over 30 epochs, at least 20. The price falls at most 12.5% an epoch and never below the floor (`UnbLaunch.closePrice_ge_floor`, `UnbLaunch.closePrice_fall_le`). Each join within an epoch pays the price the joins so far have pushed up, so a wave prices itself (`UnbLaunch.joinPrice_mono_joins`), as fee markets raise a base price with demand [6]. Organic joins stay below the minimum mean, so the price sits at the floor (modelled).

**Filling it.** Listing needs nothing up front. Bounty UNB fills the bond first; then the contract withholds 50% of each USDC claim, swaps it into the bond, and stops at the wallet's target (§9) (`Unb.withhold_pays_at_least_half`, `UnbShare.withhold_to_target`). Withheld UNB stays the wallet's. One accepted first-phase bounty fills a floor bond.

**What it prices.** Identities in bulk [7], since buying many bonds at once climbs the price rule and the pool's convex cost [2] (`UnbLaunch.sybil_bonds_cost`); and provable fraud, which forfeits the filled bond and every unvested claim, all burned. Nothing else forfeits it. The opening price and floor were sized for a superseded design with assigned holder sets (whitepaper Appendix C), and they stand until the owner re-sizes them.

**What can't be sold.** Renting control is cheaper than buying stake [16], so an identity that changes owner counts as having left: its bond unbonds to the seller and the buyer starts with no record.

## 9. The bond target

Stake backs the market share a wallet earns and never buys picks. A wallet that takes more of the fees can harm more callers, so it owes a larger bond and fraud forfeits more. Wallet *a*'s target is

*T*<sub>a</sub> = max(*B*<sub>a</sub>, ⌈*B*<sub>a</sub> · *m* · φ<sub>a</sub> / φ̄⌉), with *m* = 1.

**Base price.** *B*<sub>a</sub> is the lowest bond price since the wallet joined. A join wave's price falls on the wallets in it and never raises an earlier wallet's target (`UnbShare.wave_never_raises_target`).

**Reference.** φ<sub>a</sub> is the wallet's claims over the last 14 epochs from payers an audit cannot link to it. φ̄ is clean fees per filled bond: the earning wallets' clean fees divided by the bonds they have filled, each counting the share of its base price it has posted, at most one. An empty bond counts as none and excess stake never counts (`UnbShare.excess_never_counts`), so idle stake moves nobody's target. Above one bond each, a wallet's share of the required stake follows its share of clean fees. No price enters (`UnbShare.target_scale_free`), and splitting into many wallets never lowers the total (`UnbShare.split_never_lowers`).

**Withholding.** A wallet short of its target has 50% of each claim withheld until the shortfall is filled. The shortfall is never skipped, and the wallet keeps every pick and its capacity. Claims count when made, before their own withholding, so claiming in rare large batches never withholds less (`UnbShare.batch_never_withholds_less_target`). Stake above the target unbonds 30 epochs after a request.

**Why stake doesn't buy share.** Only fraud is provable, so a weak route forfeits nothing, and borrowed UNB would make share cheap. Anyone may back a wallet's top-up; the UNB becomes the wallet's (Appendix C).

## 10. Capacity

A wallet's entries take paid fees up to $2.00 a day plus 0.2 times its clean fees to date, those from unlinked payers on passed uses. Capacity reads no stake (`Unb.capacity_ignores_stake`).

A fee counts toward capacity when claimed and drops out if fraud forfeits it or its payer is later found linked; vesting still holds what the wallet can withdraw (Appendix C).

## 11. Allocation

Genesis allocates the whole supply once (Table 2a). Investors, if any, hold through the team line. The reserve and the public pool belong to no one.

| Holder | Share | Moves only as | Status |
|---|---|---|---|
| Public launch pool | 67% | Open market at launch, via the Argus launchpad; LP lock open | proposed |
| Rewards reserve, in the utility contract | 10% | Indexer sponsorships (Section 7), bounties, builders' releases, onboarding | launch |
| Treasury | 5% + 10% | Locked 3 months and 6 months (Section 12) | launch |
| Team, any investors | 8% | Locked 3 months | launch |
| Airdrop | none | | launch |

**Table 2a.** Allocation at genesis. Nothing is minted later.

The team intends to buy up to 7% of supply at launch, from disclosed wallets: insider UNB, not an allocation and not outside demand. A 4% trade tax (proposed) funds Unbrowse, which adds its own pool later.

The reserve's builders part moves only to indexers, never to the pool or to Unbrowse (`UnbLaunch.builders_only_to_indexers`, `UnbLaunch.builders_never_to_pool`). The contract releases 1 UNB per UNB of reserve reward paid for a route accepted under review, with that payout, so the founder never picks the recipient [18]; a clock would push UNB into a thin pool (Appendix B). Buyer-funded bounties release none, since a builder funding its own would get $1.78 back per $1 [17]; on them it pays only the match.

```
 Genesis 1,000,000,000 UNB
   Public pool 67% --> open market at launch
   Reserve 10%     --> bounty rewards, builders (never the pool), onboarding
   Treasury 5% + 10% --> locked 3 months / 6 months
   Team 8%         --> locked 3 months
 Fees in USDC --5%--> pool --> UNB bought and destroyed
```

## 12. Vesting

Four clocks each stop one way to cheat. Withdrawals wait 2 epochs, so a payer can't leave before payees claim. Claims vest for 14 epochs, the fraud-proof window, and are never clawed back after it (`Unb.forfeit_spares_vested`). A leaving wallet's bond returns after 30 epochs, so late fraud still finds it. Unbrowse's lines unlock by time alone: nothing at launch, the team and first treasury tranche after 3 months, the second after 6 months (`Unb.vest_ignores_volume`, `UnbLaunch.locked_releases_nothing`, `UnbLaunch.team_release_bounds`).

| Months after launch | 0 | 2 | 3 | 6 | 48 |
|---|---|---|---|---|---|
| Public launch pool | 670 | 670 | 670 | 670 | 670 |
| Team and treasury | 0 | 0 | 130 | 230 | 230 |
| **Unlocked by schedule, at most** | **670** | **670** | **800** | **900** | **900** |

**Table 2b.** Unlocked supply, millions of UNB (Table 2a). Reserve UNB moves only as earned; at the simulated rates (Appendix B) it would run out before month 48, so its caps are open.

## 13. Onboarding

The reserve pays for newcomers' first steps under budgets in UNB: at most 50,000 UNB a day, 35,000 UNB of it for sponsored first writes and 15,000 UNB for trial credits, and 20,000,000 UNB in all. It sells UNB in the pool to pay in USDC, disclosed. A new identity gets its first 3 writes sponsored. After an eligibility deposit of $5.00, which stays its own, it may get trial credit of $0.10, or 5 times that with proof of personhood. A call paid from credit pays nobody, so farming it gains nothing (`Unb.credit_farming_gains_nothing`).

## 14. The burn and the supply

UNB is minted once. Burns remove it: the burn share of every fee and bounty payout, the serving share of failed uses under the refund right, forfeited bonds and claims, the cost of rejected bounty submissions, and lost re-run bonds. Nothing mints, so the unburned supply only falls (`UnbLaunch.lrun_total`, `Unb.circulating_never_grows`).

The fee burn is a buyback, and we call it one. Each claim adds 5% of the fee, in USDC, to a buffer. Once an epoch anyone may call the batch, which swaps the buffer for UNB in the pool, at most 0.5% of the pool's USDC reserve, and destroys it; the rest waits. No price feed enters, and a claim of a few cents never pays for its own swap. The caller gets its gas back plus the relayer margin, 10%. Whether the batch sets a minimum output is open.

The burn is the one share no self-payer recovers (`Unb.wash_never_free`). It pays nobody: it removes UNB from a supply that nothing adds to. Burns raise the share of live supply held by whoever doesn't sell, Unbrowse's locked UNB and the reserve included (`UnbLaunch.burn_raises_founder_live_share`).

## 15. Where demand for UNB comes from

UNB carries no claim on fees, no redemption and no floor, and the market sets its price. The protocol ties demand for it to activity in four ways (Table 3).

| Source | Scales with |
|---|---|
| The burn | Dollar volume of calls |
| Bonds | Earning wallets, each one's share of clean fees, and the bond price |
| Bounties, swapped from USDC | Spending on new routes |
| Forfeits, burned | Fraud |

**Table 3.** What ties demand for UNB to activity.

The burn is the only direct link to use. The target decides who holds the stake more than how much there is: modelled, ten times the calls locked about the same UNB (Appendix C). We rejected a bond price that rises with total fees, because it would loop use, the UNB price and the bond's dollar cost together [11].

Arriving early helps a builder: the earliest listing wins ties, records compound into capacity and the refund right, and early budgets run out.

UNB carries no vote: rules change only by a deployment users choose to join.

## 16. Why the token must exist

Bitcoin pays strangers in its own coin to keep a ledger nobody owns, before there is revenue, and lets fees take over later [19]. A shared map has the same problem: the sites agents will need next year have no buyers yet. Dollars carry use well and fail four jobs.

1. **Paying before revenue.** With no buyers there are no fees to pay builders from. The reserve pays them in UNB (§7).
2. **Ownership.** Wages end with the job. Bounty UNB leaves builders holding part of what the map becomes [3, 4].
3. **A bond the network controls.** A stablecoin's issuer can freeze an address, so a bond held in it isn't the network's to burn. UNB's supply is fixed by the contracts, and a forfeit burns it.
4. **A point to coordinate on.** Anyone may fork the code. Nobody can fork the bonds, the bounties or the market.

UNB has no issuance, so every UNB a builder gets rides on a delivered route, and the burn ties use to supply as Ethereum's base-fee burn does [20]. Holding UNB is how a wallet takes part, and its value follows paid use: the burn grows with the dollar volume of calls, bounties turn buyers' dollars into builders' UNB, each listing wallet's bond grows with the fees it earns, and supply only falls. UNB can appreciate as paid use grows and fall when it doesn't. The protocol promises no price and no return (§18).

## 17. The founder's role, in money

At launch the founder, Unbrowse's wallet, judges first-phase bounties alone and lists the first routes. Unbrowse discloses its locks, its wallets and its launch buy. Picks and pay follow results, never stake (`Unb.payout_ignores_stake`), so a large holding can't buy traffic. The handover needs no contract change: others' listings overtake the founder's, the builders part drains, the second reviewers join and the first phase ends. Modelled on an assumed listing rate, the founder's share of listed routes falls below half at about month 2. If others list few routes, the handover stalls.

## 18. Economic risks

| Risk | What limits it | What remains |
|---|---|---|
| Price moves | Fees and earnings are in USDC; capacity and targets read no price. | Bonds, bounties and onboarding are in UNB. Modelled: after an 80% fall a bond keeps about a fifth of its dollar value; a five-fold rise makes a newcomer's bond about 4.6 times as costly. |
| Withholding slows growers | Withheld UNB stays the wallet's; the pilot sets *m*. | Modelled: 12% of claims withheld, the top tenth of wallets 67 days short; at half the multiple, 6% and 27 days. |
| Unlocks | Unbrowse moves nothing before month 3; reserve UNB moves only as earned. | 130M unlocks at month 3 and 230M by month 6. The sell-off model has not been re-run on this allocation. |
| Insider buying | The team's launch buy, up to 7%, is from disclosed wallets. | It is team-held, not demand; with it insiders may hold 30% by month 6. |
| Founder trust | Reserve in a contract, reasons on chain, a second reviewer group, disclosure. | Sole judge in year one. |
| Small revenue for a long time | Budgets cap the reserve. | The burn, the match and the handover scale with paid use; a 10% reserve may run out first (Table 2b). |

**Table 4.** Economic risks (Appendices B and C).

Clean fees set capacity and every target, and the payer audit that defines them is open. Nobody has modelled net UNB flow through the pool at pilot volumes. Anyone could lend UNB, letting a fake identity rent a bond. A legal opinion on the distribution and the burn is a gate before the token (whitepaper §9).

## 19. Conclusion

Dollars carry use, where a price has to hold still, and UNB carries growth and the bond. The bond follows the fees a wallet has earned, and every subsidy stays inside the burned share of each dollar.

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

**Reserve phases.** Twelve founder-judged months and then the match alone spends about 25% of the reserve by month 12 and 31% by month 48 on bounties, and about 42% with onboarding. The match alone from the start pays almost nothing before buyers arrive: 10 builders at month 12 against 54. Founder-judged bounties for all 48 months fill far more newcomers' bonds (73% against 2% of the month-12 cohort) but keep the founder as sole judge for four years and spend the reserve by month 48.

**Onboarding.** At the full daily budget, with recipients selling at once, the month-12 price falls about 21% and the lifetime cap is reached near month 13. At 20,000 UNB a day the price falls about 9% and the cap is reached near month 33.

**Bond and price.** Organic joins stay below the rule's minimum mean, so the bond reaches its floor within about two weeks. An 80% crash at month 6 cut a bond's dollar value to 0.21 of its level; a five-fold rise raised it 4.57 times. Holders other than the founder held 15% (month 6) to 31% (month 12) of the UNB an 80% sell-off would need.

## Appendix C. The bond target and a new contributor

**Backing a wallet.** Anyone may supply UNB for a top-up the wallet signs. It becomes the wallet's, burns with the bond on fraud (`UnbShare.backer_part_forfeited`) and unbonds to the wallet alone. The contract records no backer and pays one nothing.

**Stake and share** (`sim/stake-share-2026-10-28/`: 300 routes, 80 wallets plus 5 a month, 365 days, 20,000 calls a day, 6 seeds). Today's rules give capital-rich wallets with weaker routes 4.6% of fees, fail 9.2% of calls, and leave original builders 95.6% of fees on copied routes. Letting stake buy share moved those to 71.2%, 11.0% and 0.8%. The target leaves all three unchanged; with the bond held at its floor and the mean as the reference, the top tenth of wallets hold 39% of stake against 11%, UNB locked rises from 6.6M to 10.5M, and 12% of claims are withheld. At 200,000 calls a day, 10.7M is locked.

**A join wave** (300 wallets listing from zero over five days; the bond peaks at 156,000 UNB). With the mean clean fees per wallet as the reference, the mean fell 72% and incumbents had 36% of claims withheld over the next 60 days. Clean fees per filled bond, with the lowest price since joining, held them to 3.1%, below the 5.9% with no wave. Pricing their targets at the current bond price instead gave 8.1%. A fee-weighted median held incumbents to 5.5% but left the top earner, with 27% of fees, holding 2.9% of the stake.

**Claim timing.** With half the wallets claiming every 30 epochs, counting fees only once vested cut that half's withholding from 8.1% to 2.2%. Counting claims when made, it rose to 11.8%.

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

346 theorems in Lean 4 across five files, with no unproved steps. A Monte Carlo run of 816,000 random scenarios checks them against independent references. Amounts are integers in each currency's smallest unit, rounded as the contracts round.

| Claim | Theorem |
|---|---|
| The split adds to the price; the burn takes the remainder, at least one unit | `Unb.split_conserves`, `Unb.burn_pos`, `Unb.burn_at_least_twentieth` |
| Paying yourself loses, by role (Table 2); never free whatever you own | `Unb.wash_route_only`, `UnbLaunch.wash_route_and_server`, `Unb.wash_own_site`, `Unb.wash_own_site_holders`, `Unb.wash_own_everything`, `Unb.wash_never_free` |
| A reward per faked dollar at most the burn share leaves faking unprofitable | `UnbDesign.wash_bound` |
| A failed use under the refund right pays nobody; refunds avoid at most the cap's share | `UnbLaunch.failed_line_pays_nobody`, `Unb.refund_avoidance_bounded`, `Unb.passed_lines_keep_right` |
| A self-funded bounty loses with the match at most the burn; a match on USDC posted leaks | `Unb.bounty_self_funding_loses`, `Unb.bounty_match_over_burn_profits`, `Unb.bounty_bought_match_never_profits`, `Unb.bounty_posted_match_leaks` |
| The bond price never falls below the floor or faster than the daily limit; more joins never lower it | `UnbLaunch.closePrice_ge_floor`, `UnbLaunch.closePrice_fall_le`, `UnbLaunch.joinPrice_mono_joins` |
| Withholding pays out at least half and stops at the target | `Unb.withhold_pays_at_least_half`, `UnbShare.withhold_to_target` |
| The target is at least the bond, reads no price, never falls by splitting, and ignores a wave and idle stake | `UnbShare.target_ge_bond`, `UnbShare.target_scale_free`, `UnbShare.split_never_lowers`, `UnbShare.wave_never_raises_target`, `UnbShare.excess_never_counts` |
| Claiming in batches never withholds less; backed stake burns on fraud and counts as one bond at most | `UnbShare.batch_never_withholds_less_target`, `UnbShare.backer_part_forfeited`, `UnbShare.fill_at_most_one` |
| Pay and capacity ignore stake | `Unb.payout_ignores_stake`, `Unb.capacity_ignores_stake` |
| Forfeit takes unvested claims and spares vested ones | `Unb.forfeit_takes_recent`, `Unb.forfeit_spares_vested` |
| Buying many bonds at once costs more than the pool's bound | `UnbLaunch.sybil_bonds_cost` |
| Supply never grows; burns raise the founder's share of live supply | `UnbLaunch.lrun_total`, `Unb.circulating_never_grows`, `UnbLaunch.burn_raises_founder_live_share` |
| Builders UNB reaches only indexers, never the pool | `UnbLaunch.builders_only_to_indexers`, `UnbLaunch.builders_never_to_pool` |
| Team and treasury move nothing before their locks end and never more than their lines; the lines sum to the supply | `UnbLaunch.locked_releases_nothing`, `UnbLaunch.team_release_bounds`, `UnbLaunch.treasury1_release_bounds`, `UnbLaunch.treasury2_release_bounds`, `UnbLaunch.argus_schedule_values`, `UnbLaunch.allocation_sums` |
| The reserve pays at most its allocation and daily budget; never the poster; once per route | `UnbLaunch.reserve_outflow_le_allocation`, `UnbLaunch.reserve_day_le_budget`, `UnbLaunch.funder_never_paid`, `UnbLaunch.builder_take_once_per_route` |
| Onboarding stays within budgets; free credit earns a farmer nothing | `UnbLaunch.onboard_within_cap`, `Unb.issue_le_budget`, `Unb.credit_farming_gains_nothing` |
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
