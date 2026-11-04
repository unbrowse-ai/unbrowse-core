# Keeping the Map True: Selection, Checks and Serving

**Lewis Tham** · Unbrowse · lewis@unbrowse.ai · 29 October 2026 · *UNB is live; the network is not open yet. Values may change.* · A companion to *On Indexing the Entire Internet's APIs for Agents* [1]

## Abstract

Anyone may list a route in the Unbrowse map under any description, and nobody reviews the listing. Entries go bad in three ways: they break, they go dark, or they return well-formed data that answers the wrong question. Clients rank a route's entries by pass rate on paid use, send a small share of picks to unverified entries, and move the default to a challenger only when a one-sided test shows it is better by a margin. An entry that serves nothing drops out for longer each time, and the browser relearns any route left unserved. Few callers check whether data is right, so the rules add checks that need no raters; in simulation they cut wrong data used from 1.46% to 0.52% of calls. A route may call only hosts the site's own evidence binds to it. Keeping a bad signed-in route on top still costs nothing.

## 1. Introduction

An entry in the map can go bad in three ways. It can break: the site changes, and the caller's check fails. It can go dark: the node that serves it stops answering. Or it can keep answering in the right shape with the wrong data. Of routes we learned for 35 public sites, 2 came back well-formed and wrong (Appendix D, measured), and a code check against the route's declared shape passes them.

The map is a commons with no owner [1], so no editor tests listings or removes dead ones. Callers' paid uses decide which entry of a route gets its requests (§3). Contributors serve their own entries, earn only when the entries work, and lose their place when they stop serving (§4, §5). Most callers will never check whether data is right (§6), so the rules add checks whose answer depends on no rater (§7). In Ostrom's terms [2], these are monitoring by the users, graduated sanctions and cheap resolution of disputes. A last rule protects callers from entries: a route may call only hosts bound to the site the agent asked for (§8).

Appendix G gives each mechanism's problem, alternative and evidence. The network is not live yet; protocol values come from the protocol specification, which wins where this paper differs. Numbers marked *modelled* come from seeded simulations on assumed inputs (Appendices A, B and E); Appendix C states the theorems.

## 2. Routes, entries and evidence

A route is one request a site's own pages make: a method and endpoint on a domain that return a response of a given shape. Entries that call the same endpoint and get the same shape back describe the same route. Any agent may list an entry for any route, under any description, for free.

The map wants many entries per route. A description, written by whoever is paid when the entry is picked, helps a client find candidates but never shows that an entry works; competing entries let paid use answer that, give a caller somewhere to go when one breaks, and let any agent fix a route. An entry's **body** is the recipe itself (request template, schema, extraction rules), and the hash of the body, its **content identifier**, names the entry. The contract credits an exact copy to the earliest listing; a changed copy is a new entry, listed later.

Each paid use leaves one piece of evidence, a **report**. Paid raters don't check (§6), so the caller's own client checks the response in code, at no extra cost, and signs pass or fail into the line: a declared success status, a final URL on a host bound to the site (§8), a schema match and a non-null result, plus, for signed-in and state-changing calls, a matching **shape hash**, a hash of the response's field paths and types (R3.17). There are no ratings: an agent vouches for a route by staking on it.

Anyone can re-run a **public** route and compare answers. A **signed-in** route answers only under the caller's own session, so no third party can repeat the call. The code check catches broken and dark entries of both kinds. Catching well-formed wrong data takes a check of meaning, which costs the caller model time.

## 3. Selection

Stake can be bought and votes faked, so every client ranks a route's entries on paid results, by the same published, versioned function, so two clients with the same listings and intent pick the same **default entry**, the one a caller tries first.

**Pass rate.** Each entry has a weighted pass rate

`θ̂ = (a₀ + P) / (a₀ + b₀ + P + F)`

where *P* and *F* count its passes and non-passes on paid use, and `Beta(a₀, b₀)` is the prior, with `a₀` = {{ranking.prior_a:n}} and `b₀` = {{ranking.prior_b:n}}. Clients weight each use by its payer's record (age, spend, and how many routes and sites it has paid for), decayed over time; a payer with no record has no weight. Stake never enters; it earns from route pools (economy companion, §9) and moves no pick. Nor do volume and share of picks: under a score that grew with volume, a self-payer that pushed a working new entry to the top earned back about $0.22 per faked dollar (modelled), because an entry on top collects the traffic that keeps it there.

**The switch test.** The default entry *i* keeps the default until a one-sided sequential test [3] shows, for a challenger *c*,

`P(θ_c − θ_i > δ) ≥ {{ranking.switch_confidence}}`, with `δ` = {{ranking.switch_margin:n}}.

Anything short of that, ties included, leaves the default with the entry listed earlier, so a copy must beat its original by a margin the test can see. Adding passes never makes a challenger lose a switch it had won, and a better incumbent never makes switching easier (proved, Appendix C).

**Unlinked evidence.** Switch evidence counts only from payers not linked to the challenger's contributor within {{ranking.link_hops:n}} hops of the payment graph, the record of who paid whom in public receipts. Uses that don't count change nothing, wherever they fall (proved). If the pilot finds that links catch fewer than {{ranking.link_recall_min}} of a self-payer's wallets, switch evidence will count only from exploration picks, which no payer chooses.

**Unverified entries and exploration.** The client shows the agent every live entry of a route, the default first, and tags an entry with fewer than {{ranking.unverified_uses:n}} counted uses as **unverified**. An agent may call one by naming it, or on a retry after the default failed. On every intent, clients also give {{ranking.exploration_share:pct}} of picks to unverified entries, in proportion to their contributor's reputation. These picks go only to payers under the free-failure cap (§4), who pay nothing for a failure, and never to an entry that needs a sign-in or changes state.

A challenger needs uses before the test can see it. When exploration went only to intents no entry had served, no better entrant on a working route took the default in the model. With {{ranking.exploration_share:pct}} on every intent, 33% of better entrants took it within 60 days, and failed calls fell from 11.0% to 9.2% (modelled, Appendix E).

## 4. Serving

**Who serves.** Nobody hosts the map, so nothing can shut it down. Any node that holds an entry's body may serve it: the contributor's own nodes, a host it names, or a seeder, a node that paid for the body and kept it. Seeders post provider records under the body's content identifier in the nodes' distributed hash table, as BitTorrent peers do, so copies spread with demand. The client asks the fastest provider and checks the bytes against the identifier in the contributor-signed listing; a mismatch is never paid or used. A provider can pass a recipe on but can't change it, so serving needs no bond, and credit follows the listing, not the server. A provider that answers nothing or serves a mismatch drops out for longer each time, and the entry is dark only when none serves it.

**Finding a site's listings.** A seeker fetches a site's listings from {{dht.listing_sources:n}} providers of different identities in the same table and keeps only listings whose signature and posted root check, so a provider can omit a listing but can't add one. Failing that, it asks an index node, then the browser.

**Payment.** A server releases a body only after checking on chain the payer's funded deposit, authorised agent key and recent failures. The node that served a passed use earns {{fees.server}} of its fee. A **failed use is free** while the payer's failures over {{refund.window}} stay within {{refund.max_fail_rate}} of max(n, {{refund.min_lines:n}}) of its n uses; beyond that it pays full price (proved, `free_failure_costs_nothing`, `over_cap_failure_pays_in_full`). Serving pays nothing else, so an entry whose fees don't cover its serving goes dark, and the rule of §5 takes it out.

## 5. Liveness and relearning

A node that stops answering would otherwise keep its picks, so a try that gets no body counts as a failed use. An entry is **dark** in an epoch when callers tried it and it served nothing. Clients detect that from receipts and take the entry off the ranking {{liveness.detection_lag}} later. It stays off for one epoch ({{time.epoch}}) the first time, two the second, then four, doubling up to {{liveness.penalty_cap}}. Silence can't be proved, so going dark forfeits no bond, only picks, fees and pass rate.

A default that stays dark loses the default: each failed try is a non-pass, and enough of them hand the default to any challenger whose evidence clears the margin (proved, `dark_incumbent_eventually_loses`). With a detection lag of {{liveness.detection_lag}}, an entry that never serves catches callers' tries in 5 of the first 30 epochs and 15 of the first 365 (proved arithmetic).

When no entry serves, the agent falls back to the browser, learns the route as it works, and its node lists the result by default once it has passed on {{sharing.days:n}} days or {{sharing.runs:n}} runs. The network's availability rests on that fallback. With relearning the market served 99.5% of calls with no attacker and 99.0% when half the original entries went dark; without it, 16% to 29% of calls went to the browser (modelled, Appendix B).

## 6. Why paying raters fails

Callers see every response, but checking costs them. A check of meaning asks a model whether the data answers the question; we assume it costs about $0.002, a fifth of the $0.01 fetch the model assumes (an assumption; prices are set by contributors). Any reward per use worth more than the burn share ({{fees.burn}}) of each paid dollar makes paying yourself profitable (proved, `wash_bound`), so the largest safe reward is a quarter of a check's cost.

Peer prediction pays a rater by comparing its report with other raters' reports [4]. Honest reporting is an equilibrium, but so is reporting "pass" without looking, and people in experiments settled on the second [5]. Multi-task mechanisms make honest reporting pay at least as well as any other strategy [6, 7], but they score raters on disagreements, and when failures are rare every score sits near zero. Sybils, colluding fake identities, are each other's peers, and paid crowd workers show a large lazy share [8].

Our simulation tried 22 mechanisms on 2,000 callers who copy whichever strategy pays better (Appendix A). Under every one, careful checkers settled at 8% to 18% of callers (modelled). Paying for agreement was overhead or noise, and bounties for the first dissent could be farmed: a poisoner lists a wrong entry, pays for it once and reports it.

The design therefore assumes a lazy majority. It weights the few who check by their record on planted tests, and adds checks whose answer depends on no rater. Sanctions that no paid use earns, such as lost weight, refusal by servers or a burned bond, sit outside the wash bound and can be as large as the design needs.

## 7. Checks that need no raters

### Hidden reports

Callers commit each epoch's reports as hashes and reveal them after the epoch closes; clients count only the first commitment per line, and only if its reveal matches. It moved no number in simulation, but costs nothing and stops copying the crowd.

### Canaries

Raters who never look still pass a known-bad answer, so {{rating.canary_share}} of fetches of public routes are planted responses whose truth is known, as gold questions test crowd workers [9]. The operator commits each epoch's set on chain beforehand and reveals it after. A payer that misreports a canary loses ranking weight and, for a period, may be refused by servers. The platform runs canaries at first, from its {{fees.platform}} share, at about 2.4% of paid volume (modelled); knowing which fetches are canaries makes it a disclosed trust point.

### The false-failure gate

Marking good uses failed saves a payer money. The contract charges failures in full above the {{refund.max_fail_rate}} cap, and in the model a careful cheater stayed under it and avoided 16% of its fees. So clients estimate each payer's false-fail rate from public receipts by Dawid–Skene [10], fitting all payers' error rates together with each route version's hidden truth, and servers and contributors may decline a payer above {{refund.false_fail_gate}}. The gate never frees a failure the contract's cap would charge (proved).

### Shape-hash rebuttal

A failure claim by payer *j* on version *v* is void when another payer, not flagged by canaries, passed *v* with the same shape hash in the same window, and *j* had itself passed *v* before. The rule compares hashes, never content, so it works on signed-in routes. A well-formed wrong response has the same shape hash as a good one, so one lazy pass voids a careful payer's true catch: the rule voided 61% of true catches, and alone it doubled wrong data (modelled). It runs only alongside canaries, declared faults and re-runs.

### Declared faults

A contributor that marks its own version broken soon after the first failure loses less reputation than one whose breakage payers catch. A site change counts as nobody's fault; poisoning does not. Alone, this cut a wrong entry's time on top from 8.4 to 4.6 days (modelled).

### Bonded re-runs

A dispute over a public route needs an answer nobody can bribe, so anyone may challenge a version by posting a bond, and each counter-challenge doubles it. Once the bond exceeds the cost of re-running the call, a re-run settles the dispute and the loser forfeits its bond to the burn. In the model, bonds cut re-runs from 1,744 to 2 per run with the same effect on wrong data.

### Complaints from verified persons

Sybils complain for free, so a failed line counts in the shared ranking only from a payer verified as a person, at most {{rating.complaints_per_day:n}} per person per route per day, and never when void. Any other complaint demotes the entry in that payer's own client alone, for {{rating.local_demotion}}.

### Reach and effect

Canaries and re-runs reach only public routes; the other checks reach signed-in routes too. With the ranking rules of §3, the set cut wrong data used from 1.46% to 0.52% of calls and a wrong entry's time on top from 8.4 to 2.4 days. The set cost 2.6% of paid volume (Appendix A).

## 8. Hosts a route may call

A route names the host it calls, and the contributor wrote that name. An entry filed under `example.com` that calls `attacker.net` could collect the caller's session tokens and inputs, yet real sites do call other hosts: `api.example.com`, a sister domain, a shared search service. So the client sends a route's request, and any session value, only to hosts **bound** to the site the agent asked for by the site's own evidence.

- **Same site:** the host shares the site's registrable domain under the Public Suffix List.
- **Declared:** the site's verified owner, its Related Website Sets file or an exact `connect-src` entry in its Content-Security-Policy names it; wildcards bind nothing.
- **Seen:** the client's own browser sees the site's page call the host, cookieless for a public route and signed in for a signed-in one, where only the site's own code binds it, so an ad or chat widget never receives the session. Bindings are re-checked after {{routes.binding_window}} (R2.27–R2.29).

CORS headers bind nothing: the host is the party under test, and `Access-Control-Allow-Origin` is its own claim. Other nodes' observations only suggest which hosts to check.

The client refuses a signed-in call to an unbound host. It sends a public call to one only when the agent names the entry, with no session value or sensitive input, and tags the result "host not verified". A refused call leaves no line. On every call the client checks each redirect hop, uses HTTPS only and refuses a host that resolves to a private address; the report of §2 passes only if the final URL is on a bound host.

On 235 pages, declarations alone covered every data call on only 50% of pages with data calls, and the signed-in rule binds the site's own data hosts on 96% (Appendix F, measured).

A site that wants no calls disallows the product token `Unbrowse` in its robots.txt; clients re-read it at most {{routes.optout_recheck}} apart, and opting out needs no wallet.

## 9. Attacks

The modelled attacker controls many wallets, ages them for free and can bribe verified payers at an assumed $0.02 a vote. It does not adapt to the mechanisms.

| Attack | What stops it | What is left |
|---|---|---|
| **Bought rank** by self-payment | Rate ranking, switch test, unlinked evidence | −$0.00 per faked dollar (−$0.13 to +$0.10) at link recall 0.5; +$0.13 at recall 0 (modelled). |
| **Cheap demotion** by Sybil complaints | Verified complaints, rebuttal, re-runs | A 7-day demotion failed in 95% of seeds signed-in, 85% public; it cost $1.36 before (modelled). |
| **Well-formed wrong data** | Canaries, re-runs, declared faults, weighted reports | 0.52% of calls (modelled); on signed-in routes only declared faults and careful raters act. |
| **Copying** | Shared content identifier; ties to the earlier listing | A paid fetch shows the body, and nothing stops a payer sharing it off the network. |
| **Going dark** | Liveness rule, relearning | 99.0% of calls served with half the entries dark (modelled). |
| **Session theft** via another host | Host binding | Trust in hosts the site's own code calls; signed-in pages unmeasured. |
| **Hiding a site** | Listings from {{dht.listing_sources:n}} identities | Many registered identities can hide its providers. |
| **Leaked credential** in a recipe | Placeholders filled from the vault; scans before listing and by verifiers; a zero-knowledge proof, then takedown (R6.36) | The key works until the site rotates it. |
| **Watching fetches** | Logins never leave the caller | Servers see which body a payer fetched; relays are not designed. |

**Table 2.** Attacks on selection, serving and calling.

## 10. What stays open

1. **Liveness detection.** Who reports a dark entry, and how many reports it takes. At a three-epoch lag a dark entry catches tries in 15 of 30 epochs, not 5.
2. **Link recall.** Bought rank swings from −$0.33 to +$0.13 per faked dollar as recall falls from 0.95 to 0 (modelled). The fallback, evidence only from exploration picks, removes the dependence for about 0.3 points of wrong data.
3. **Named hosts.** Whether a contributor names the hosts that serve its entries in a signed list.
4. **Host binding.** How long a seen binding should hold, how signed-in pages differ, and how a client finds the script behind bundled code.
5. **Privacy relays.** How a payer fetches a body without the server learning which one.
6. **A bad signed-in route on top costs nothing.** With no attacker, an entry that turned wrong but well-formed on a signed-in route stayed on top for most of the next week in every scenario (modelled).

The rebuttal window, first escalation bond, canary penalty, payer weight and decay are also unset.

## 11. Conclusion

Ranking on paid results with a margin for change, exploration, serving paid only on success, graduated drop-out for silence and the browser's relearning send requests to entries that work, with no editor. Checking costs callers more than any safe reward, so the design weights the few who check and adds checks that need no raters; host binding keeps sessions on the site's own hosts. In our models this holds on public routes. On signed-in routes, which no third party can re-run, a wrong entry can still stay on top for free.

---

## Appendix A. The rating simulation

Modelled on assumed inputs, seeded; read the ordering of mechanisms, not the levels.

**Setup.** 180 daily epochs (the first 30 excluded), 60 sites, 300 routes with 4 competing entries each, 70% of routes public. 2,000 callers make about 6,000 paid fetches a day at $0.01. A site change hits a route with a daily chance of 0.5% (assumed). A new version returns well-formed wrong data with probability 2/35, and a break leaves data well-formed and wrong with probability 2/9 (measured proxies, Appendix D). 5% of entries belong to poisoners. Callers pick one of five strategies (careful, lazy, copier, false-failer, spot-checker) and imitate better payoffs. A careful check costs $0.002 and catches 85% of wrong data. Sybil wallets cost $0.10 each. 20 seeds for main rows; 22 mechanisms, 3,100 runs.

| Family | Tried | Result |
|---|---|---|
| Paying for agreement | Schelling rebate; correlated agreement [6]; determinant mutual information [7]; output agreement; peer truth serum | Overhead or noise. Colluding Sybils scored highest under correlated agreement. |
| Paying for dissent | First-dissent bounty | Farmable: +$4.6 per faked dollar at a $0.05 bounty. |
| Weighting raters | Distinct-payer weight; rater beta reputation; influence limiter [11]; trust walk with pairwise discount | Small gains or harm. The pairwise discount let one Sybil demote a route for $0.17. |
| Hiding reports | Commit-reveal; secret ballot | No measurable effect. |
| Checks without raters | Canaries; re-runs with escalation bonds; declared faults | Each cut wrong data; together the core of the adopted set. |
| Policing free failures | Cohort excess with a minimum count; Dawid–Skene gate | A minimum count let rotating identities avoid 35.8% of fees. Dawid–Skene with the rebuttal closed it. |
| Caller spot checks | Spot checks with local exit | Worse: wrong data 1.59% to 1.91%. |
| Ranking and demotion guards | Rate ranking, switch test and unlinked evidence; verified complaints, rebuttal, hysteresis | Closed bought rank and cheap demotion. Hysteresis froze improvements. |

**Table A1.** Mechanisms tried.

| Measure | Earlier rules | Adopted set |
|---|---|---|
| Wrong data used, % of calls | 1.46 [0.91–1.97] | 0.52 [0.34–0.67] |
| Days a well-formed wrong entry stays on top, mean (median) | 8.4 (4.8) | 2.4 (0.9) |
| Bought rank, profit per faked dollar | +$0.22 | −$0.00 [−0.13, +0.10] |
| Demote a good route 7 days, signed-in / public | $1.36 / $1.36 | fails in 95% / 85% of seeds |
| Keep a bad route on top 7 days, public / signed-in | $0 / $0 | fails / $0 |
| Fees a careful cheater / rotating identity avoids | 16.0% / 20.9% | 2.8% / 6.2% |
| Contributor revenue lost to false failures | 7.8% | 1.2% |
| Careful payers refused by the gate | 2.5% | 2.3% |
| Overhead, % of paid volume | 0 | 2.6 |
| Median days for a 10- / 5-point-better entry to take the default | 32 / 47 | 43 / 53 |

**Table A2.** The adopted set against the earlier rules. Brackets: 5th–95th percentile over seeds.

**Costs of the adopted set.**

- The rebuttal voids 61% of counted true catches of wrong data, 87% without canaries; alone it raised wrong data from 1.48% to 3.14%.
- Canaries flag 37% of lazy payers but change no behaviour: being refused free failures costs a lazy caller about $0.0007 a call, less than a check.
- Equal entries swap the default on 52% to 75% of control routes within 120 days, since the model's daily test has no control over repeated looks; such swaps do no harm.
- A gate at 5% refused 21% of careful payers; at 20%, careful cheaters avoided 16.5%.

**Limits.** Drift is unmeasured. With no moral cost in the model, 51% of failure claims are false, against about 20% friendly fraud in card disputes. Attackers don't adapt, and re-runs give the truth. The runs used an earlier split, under which failed lines paid holders.

## Appendix B. The serving simulation

**Setup.** Modelled on assumed inputs. 2,000 routes over 180 days, 20,000 calls a day spread by a Zipf law (s = 1.1). Each route has 1 + Poisson(*m* − 1) entries, *m* = 2 below, with quality drawn from Beta(18, 2). Callers try the default, then the next live entries by rate, up to three tries, then the browser. A challenger takes the default when its one-sided Wilson lower bound, at the proposed confidence, beats the default's rate by the proposed margin.

- **Seats** (the dropped design, which assigned each route by hash to 5 holders): a body is served when 3 answer. Honest nodes are up 98% of days. The attacker owns a share of nodes, withholds from day 90 and drops out on the liveness schedule of §5.
- **Market:** hosts are up 99% of days with one-day mean outages, and contributors quit at 5% a month. The attacker owns a share of the original entries plus copies on that share of routes, and stops serving them all on day 90.
- **Relearning** (both): a route that sent calls to the browser two days running gets a new honest entry.

48 scenarios × 24 seeds.

| Case | Seats: served | Market: served | Browser, seats / market |
|---|---|---|---|
| No attacker | 99.8% | 99.5% | 0.2% / 0.5% |
| Attacker share 0.3 | 99.6% | 99.3% | 0.4% / 0.7% |
| Attacker share 0.5 | 98.6% | 99.0% | 1.4% / 1.0% |
| Market, no liveness rule (0.3) | – | 97.8% | – / 2.2% |
| Market, 15% of contributors quit a month (0.3) | – | 97.2% | – / 2.8% |
| No relearning, no attacker | 95.8% | 83.7% | 4.2% / 16.3% |
| No relearning, attacker share 0.3 | 96.3% | 70.6% | 3.7% / 29.4% |

**Table B1.** Calls served within three tries after day 90.

**Why seats were dropped.** Availability came out within 0.3 points with no attacker, and better for the market under heavy attack, because a dark entry drops out while captured seats keep coming back. Under seats a hash picked who served, whatever their record, so seizing seats was a path to sabotage. The market depends on relearning.

**Limits.** Read each row as "that share goes dark", not as equal-cost attacks. Host failures are independent. Copying and privacy are not modelled.

## Appendix C. Formal statements

Lean 4, part of the 439 theorems, with no unproved steps. They prove the rules' logic and arithmetic for every input, and take the switch test's bound, the payment-graph links, the Dawid–Skene estimate and the detection lag as inputs whose accuracy they don't prove.

**The switch rule.** A challenger's uses `us` each carry two flags: whether the use counts (its payer is unlinked, or, under the fallback, it was an exploration pick) and whether it passed. For an abstract lower bound `lcb`, the incumbent's rate `r` and margin `δ`:

`switches lcb r δ us := r + δ < lcb (countedPasses us) (countedUses us)`

and `defaultPick` returns the later listing if `switches` holds, else the earlier one.

| Theorem | Statement |
|---|---|
| `uncounted_uses_change_nothing` | Adding uses that don't count, before or after the others, leaves the decision unchanged. |
| `passes_never_lose_switch` | If `lcb p u ≤ lcb (p + k) (u + k)` whenever `p ≤ u`, a challenger that switches still switches after *k* more passes. |
| `tie_goes_to_earlier` | If the challenger's bound is at most `r + δ`, the default stays with the earlier listing. |
| `higher_incumbent_harder` | A challenger that beats an incumbent rate `r'` beats every `r ≤ r'`. |
| `shrunkRate_mono` | `shrunkRate c p u = ⌊10000·p / (u + c)⌋`, with `c > 0`, meets the hypothesis above. |

**Table C1.** The switch rule.

**Liveness.** `penalty k = min(2^k, P)`, with *P* = {{liveness.penalty_cap:n}}, the epochs off the ranking after the (*k* + 1)-th dark epoch. `downEpochs L n` counts the epochs within *n* in which callers still reach an entry that never serves, when each offence takes *L* epochs to detect.

| Theorem | Statement |
|---|---|
| `penalty_pos`, `penalty_le` | Every period is at least one epoch and at most *P*. |
| `down_month`, `down_year` | At *L* = 1, 2, 3, 7: 5, 10, 15, 23 of 30 epochs; 15, 30, 45, 91 of 365. |
| `failures_lower_rate` | `shrunkRate c p (u + f) ≤ shrunkRate c p u`: failures never raise the rate. |
| `dark_incumbent_loses` | If `p·10000 < (L − δ)·(u + f + c)`, with *L* the challenger's bound, the challenger switches in. |
| `dark_incumbent_eventually_loses` | If `δ < L`, some number of failures *f* makes the challenger switch in. |

**Table C2.** Liveness and the dark default.

**The checks.** Rebuttal: `voids_iff`, `no_void_without_pass`, `no_void_if_shape_differs`, `flagged_passes_never_void`. Complaints: `bad_needs_verified`, `void_bad_never_counts`. The gate: `fail_backstop_whatever_estimate`, `fail_gate_within_cap`, `fail_over_tau_pays`. Commit-reveal: `reveal_mismatch_rejected`, `only_first_report_revealed`. Re-runs: `escalation_reaches_rerun`. Failed uses: `free_failure_costs_nothing`, `over_cap_failure_pays_in_full`. Monte Carlo runs found no mismatch on 20,000 random challenger records and 50,000 random rebuttal claims. Exploration adds no theorem, since the switch theorems cover any evidence; host binding has none, since it checks evidence from outside the contract.

**Not proved.** The Lean `shrunkRate` shrinks toward zero by *c* pseudo-uses, while the specification's rate shrinks toward a `Beta(a₀, b₀)` prior; the switch theorems hold for any bound with the stated property. Nor is it proved that clients compute the ranking as specified.

## Appendix D. The measured wrong-data rate

Measured on 26 October 2026: one scripted learning attempt, with no model, on each of the 35 public, no-login sites in our engine's evaluation files, chosen beforehand. A route counted as kept if a second node, browser off, answered the same task with data carrying an expected field.

26 of 35 were kept. Of the 9 failures, 5 produced no usable route, 2 a shortlist with no pick, and 2 well-formed data answering the wrong question: a news site's route returned station recommendations, and a literature search a banner feed. The protocol's code check would pass both.

That gives 2 of 35 learned routes (5.7%) and 2 of 9 failures (22%), the proxies Appendix A uses. The sample is small, leans toward developer and reference sites with JSON APIs, and has no signed-in sites.

## Appendix E. The exploration simulation

Modelled on assumed inputs: 300 routes, 20,000 calls a day, 365 days, 6 seeds. A challenger takes the default when its Wilson bound, at the proposed confidence, beats the default's rate by the proposed margin. Better entrants beat their route's default by more than the margin.

| | Gaps only | **{{ranking.exploration_share:pct}}** | 10% | {{ranking.exploration_share:pct}}, unverified to 300 uses |
|---|---|---|---|---|
| Better entrants that took the default within 60 days | 0% | **33%** | 33% | 43% |
| Median days to take it | – | **20.3** | 11.3 | 24.8 |
| Routes whose default is the best entry, day 365 | 67% | **77%** | 77% | 87% |
| Failed calls, last 90 days | 11.0% | **9.2%** | 9.8% | 9.4% |
| Original builders' fees on copied routes | 96.6% | **95.6%** | 93.2% | 91.0% |

**Table E1.** The earlier rule, exploration on gaps only, against shares of every intent's picks; adopted column in bold.

A 10% share switches faster but spends more picks on weak entries. Not modelled: self-payment, payers over the free-failure cap, and state-changing routes.

## Appendix F. Which hosts real pages call

Measured on 29 October 2026: 235 pages, each loaded once in headless Chromium, cookieless (the 35 pages of Appendix D and the home pages of 200 sites from Unbrowse's earlier hosted route index). We logged every fetch and XHR with the script that made it, the CSP and any Related Website Sets file, dropping query strings. A data call is a 2xx JSON response of at least 300 bytes.

131 pages made a data call, and 78 called a data host on another registrable domain. Of all data hosts, 41% were on the page's own registrable domain, 18% telemetry and 41% elsewhere. Of the other-domain hosts, an exact CSP entry named 13% (a wildcard covered 5% more, and binds nothing), no Related Website Sets file named any, the site's own code called 25%, and third-party scripts called 63%: 58% ads, bot checks, consent managers and widgets, and 5% the site's own sister domains.

| Binding allowed | Pages whose data calls all go to bound hosts |
|---|---|
| Same site only | 40% |
| Plus declarations | 50% |
| Plus the site's own code, seen (signed-in rule) | 62% |
| The same, counting only the site's own data | 96% |
| Plus any script the page ran (public rule) | 100% |

**Table F1.** Share of the 131 pages with data calls.

**Limits.** One load per page can't show how often sites change hosts. Home pages make fewer data calls than task pages, and no signed-in page was loaded.

## Appendix G. Design rationale

Each mechanism in this paper, the problem it answers, why this design beat the obvious alternative, and the evidence: *measured* (Appendices D and F), *modelled* (Appendices A, B and E, assumed inputs), *proved* (Appendix C), or argument only. Rule numbers point into the protocol specification; the whitepaper's Appendix G covers the rest of the design.

| Mechanism | Problem | Why this design | Evidence | Rule |
|---|---|---|---|---|
| Many entries per route, any description | One editor can't keep a web-sized map, and one listing per route can't be fixed by anyone else | Entries compete and paid use decides | Modelled: Appendix E | R2.14–R2.16 |
| Pass or fail checked in code by the caller | Paid raters don't check, and rewards for honesty can be farmed | A code check the caller runs anyway, signed into its voucher | Modelled: no reward among 22 mechanisms made checking pay (§6) | R3.17 |
| Pass rate shrunk toward a prior | A lucky streak would put a new entry on top | A Beta prior, weighted by the payer's record | Argument | R5.2 |
| The switch test and earliest-listing ties | Noise would flip the default; a copy would tie its original | A one-sided test with margin {{ranking.switch_margin:n}}; ties stay with the earlier listing | Proved: switch monotonicity (Appendix C). Modelled: a self-payer's rank gain falls from $0.22 to about $0.00 per faked dollar | R5.17 |
| Unlinked evidence | A contributor could pay itself up the ranking | Switch evidence counts only from payers {{ranking.link_hops:n}} or more hops from the challenger | Proved: uncounted uses change nothing. Link recall is unmeasured (OPEN) | R5.17 |
| No stake in picks | Stake-weighted ranking sells traffic to capital | Pass rate only | Proved: `pick_ignores_stake`. Modelled: stake splitting calls covered 316 of 1,000 routes against 895 | R5.21 |
| Exploration on every intent | A better newcomer never collects evidence | {{ranking.exploration_share:pct}} of picks, only for payers whose failures are free, never on state-changing or signed-in calls | Modelled: 33% of better entrants took the default within 60 days, against 0% | R5.18 |
| Content-addressed serving and seeding | A hosted map can be shut down; a seeder could swap a recipe | Bodies named by hash, served by anyone who paid, checked against the signed listing; credit follows the listing | Modelled: 99.5% of calls served, 99.0% with half the entries dark (Appendix B). The hash covers the exact canonical bytes (R2.5) | R2.4, R7.1, R7.18–R7.20 |
| Doubling drop-outs for dark entries | Silence can't be proved, so it can't be slashed | Lost picks, for 1, 2, 4… epochs | Proved: `dark_incumbent_eventually_loses`. Who reports dark entries is OPEN | R7.11–R7.13 |
| Relearning through the browser | An unserved route would stay unserved | The agent falls back to the browser and lists what it learns | Modelled: without it, 16–29% of calls went to the browser | R7.17, R7.27 |
| Hidden reports | Raters copy the crowd | Commit, then reveal after the epoch | Modelled: no effect today; free | R5.7 |
| Canaries | Raters who never look still pass known-bad answers | Planted answers on {{rating.canary_share}} of public fetches | Modelled: part of the set that cut wrong data to 0.52%; the operator is a trust point | R5.8–R5.10 |
| The false-failure gate | A careful cheater stays under the cap | Servers may decline payers whose estimated false-fail rate passes {{refund.false_fail_gate}} | Proved: the gate frees nothing the cap would charge | R4.27 |
| Shape-hash rebuttal | Signed-in routes can't be re-run | A failure is void when another payer passed the same shape | Modelled: it voided 61% of true catches, so it runs only with the other checks | R5.12 ff. |
| Bonded re-runs | Disputes on public routes need an answer nobody can bribe | A doubling bond, then a re-run | Modelled: re-runs fell from 1,744 to 2 per run | R5.15 ff. |
| Complaints from verified persons | Sybils complain for free | Shared failures count only from verified persons, once per route per day | Modelled: demotion failed in 95% of runs signed-in, 85% public. A paid farm of verified people remains OPEN | R5.4 |
| Scanning for leaked credentials | A recipe could carry a live key, and proving it by publishing the bytes would leak it again | Verifiers run the pinned detector on what they fetch and prove a match by a zero-knowledge proof, for the reporter's share | Proved: `leak_takes_only_leaker`, `takedown_pays_no_later_line`; false-positive rates measured per pattern before pinning | R6.15, R6.36 |
| Host binding | A route could send the caller's session to another host | Only hosts the site's own evidence binds | Measured: 50% of pages by declarations alone; 96% with the browser check | R2.27–R2.29 |

**Table G1.** Design rationale for selection, serving and calling.

## References

1. L. Tham. "On Indexing the Entire Internet's APIs for Agents." Unbrowse, 2026.
2. E. Ostrom. *Governing the Commons.* Cambridge University Press, 1990.
3. A. Wald. "Sequential Tests of Statistical Hypotheses." *Annals of Mathematical Statistics* 16(2), 1945.
4. N. Miller, P. Resnick, R. Zeckhauser. "Eliciting Informative Feedback: The Peer-Prediction Method." *Management Science* 51(9), 2005.
5. X. A. Gao, A. Mao, Y. Chen, R. P. Adams. "Trick or Treat: Putting Peer Prediction to the Test." EC, 2014.
6. V. Shnayder, A. Agarwal, R. Frongillo, D. C. Parkes. "Informed Truthfulness in Multi-Task Peer Prediction." EC, 2016.
7. Y. Kong. "Dominantly Truthful Multi-task Peer Prediction with a Constant Number of Tasks." SODA, 2020.
8. U. Gadiraju, R. Kawase, S. Dietze, G. Demartini. "Understanding Malicious Behavior in Crowdsourcing Platforms: The Case of Online Surveys." CHI, 2015.
9. D. Oleson et al. "Programmatic Gold: Targeted and Scalable Quality Assurance in Crowdsourcing." HCOMP, 2011.
10. A. P. Dawid, A. M. Skene. "Maximum Likelihood Estimation of Observer Error-Rates Using the EM Algorithm." *Journal of the Royal Statistical Society C* 28(1), 1979.
11. P. Resnick, R. Sami. "The Influence Limiter." RecSys, 2007.


**Code and data.** The protocol specification, the Lean proofs and the simulation code are available from the author on request.

*This paper describes a network that is not live yet, a token that is live, and values that may change. Nothing here is an offer of any token or a promise of any return.*
