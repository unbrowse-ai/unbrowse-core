# Stake routes: bounties pay for builds, stake earns the routes

How the next deployment pays for routes: there's no credit to a route's first lister, bounties pay builders out of
escrow, nodes post bounties where a route is missing, and a route's whole contributor share goes to the stake on it.
Written for engineers changing Settlement, Bounties or the node. What runs today is in [MONEY.md](MONEY.md) and
[LISTINGS.md](LISTINGS.md); this page says what changes against them.

**Status: chosen, not built.** Lewis chose this design on 7 November 2026, after the model runs in papers PR #99 (V30 to
V37). It replaces the entry share (R6.25: 70% of the contributor share to the entry's lister) and credit as income
(R2.18), and with them the route token (papers PR #95, spec §96) and route coins (spec §101, core #236), none of which
is on main. Reversing adopted rules is steefpls's to review, so this waits on him. The spec section is still to be
written in the papers repo. Numbers in [brackets] are proposals. The repair slice and the bounty shares are token
numbers, so they change only on Lewis's word.

- [1. Why](#1-why)
- [2. The loop](#2-the-loop)
- [3. The rules](#3-the-rules)
- [4. What changes in the code](#4-what-changes-in-the-code)
- [5. Peers that don't move](#5-peers-that-dont-move)
- [6. Attacks, priced](#6-attacks-priced)
- [7. What the model says](#7-what-the-model-says)
- [8. Open points](#8-open-points)

---

## 1. Why

Lewis, 7 November 2026: "what if made fraud free market based too and removed credit because we have bounties
already", and "they should still make money from stkaing the routes".

Today the first lister of an entry is paid 70% of its contributor share for as long as the entry is used. That pays
builders, but it's also the source of every fight over a route: copies, `correctCredit`, relists, variants and rugs. It
also pays rent on easy routes an agent learned with no work.

Under this design a bounty pays for the work, once, and the stake on a route earns what the route earns. Builders get
their bounty as stake on the route they built, so they keep earning while it works. Nodes that need a route that
doesn't exist post the bounty for it themselves, a small share of what browsing the site costs them on each miss.

## 2. The loop

```mermaid
flowchart TB
    miss["A node needs a site with no route<br/>(its browser walks the page, about $0.126)"] -->|"pledges [10%] of that, in UNB"| bounty["The site's bounty<br/>(Bounties)"]
    treasury["Unbrowse's 8% of supply,<br/>posted at its own pace"] --> bounty
    repair["Repair slice:<br/>[50%] of route pool income"] --> bounty
    bounty -->|"a builder lists the route and reports it"| built["The route, live"]
    built -->|"[25] distinct identities<br/>pay for it"| release{"release"}
    release -->|"builder's part, as stake in its name"| pool["The route's pool<br/>(RouteStakes)"]
    release -->|"pledgers' rest, as stake in their names"| pool
    release -->|"5% burn, 5% platform"| out["Burn, platform"]
    fees["Each paid fetch"] -->|"55% contributor share, all of it"| pool
    pool -->|"pro rata to stake"| stakers["Builder, pledgers, lister's default stake,<br/>callers who stake"]
    pool -->|"[50%]"| repair
    built -->|"breaks"| reopen["reopen: stake back to the bounty"]
    reopen --> bounty
```

The other parts of each fee are unchanged: 30% to the website's escrow, 5% to the servers the line names, 5% to the
platform, 5% burned.

## 3. The rules

Each rule says whether it is a contract rule or a client rule, and why a peer follows it. Contract rules move money, so
no client can choose otherwise. A client rule holds only if a peer does better by following it.

1. **No credit as income.** The whole 55% contributor share of a passed line goes to the route's pool and is paid pro
   rata to the stake on the route (today it gets 30% of it, and all of it only when no stake counts). No lister is paid
   for being first, so the copy rule, `correctCredit`'s income effect, `listing.credit_final` and royalty units have
   nothing left to decide. *(contract)*
2. **Bounties pay for builds, out of escrow.** A bounty's builder part is released only once [25] distinct paying
   identities have paid for the route. Settlement counts them from claimed lines: under §77 each identity pays an
   entry's first fetch once, so the count of claimed paid lines on an entry is its count of payers. If the route dies
   before that, the bounty stays open for the next builder. *(contract)*
3. **Builders earn as their routes' first stakers.** The builder's part is staked on the route it built, as Bounties
   does today (`settlement.bounty`, R8.10), and earns the pool like any stake, with §93's early weight. A builder keeps
   earning while the route is used and passes, and leaves by unstaking. *(contract)*
4. **Listers stake on what they list, by default.** A lister's node buys UNB with [1%] of its balance and stakes it on
   each route it lists, so every lister owns some of what it lists. An owner can turn it off and rely on bounties. Lewis:
   "a default self purchase of 1% of balance for whatever the lister lists so they own some by default, but they dont
   have to". *(client default; the stake is ordinary `stakeOn`)*
5. **A bounty is posted where a route is missing.** When a node needs a site with no route, its browser walks the page.
   By default the node pledges [10%] of that cost, in UNB, to the site's bounty each time. The money lands on the sites
   agents actually hit, because a bounty names its site (spec §80). The part not paid to the builder stays staked on
   the route in the pledgers' names, so a pledge earns the route's pool once the route exists. Lewis: "arent bounties
   intentional if they need to get a route that doesnt exist". *(client default for the pledge; contract for the
   bounty)*

   A node gains by pledging: it pays the browse on every miss until someone builds the route, and its pledge comes back
   as stake. It gains more if others pay instead, so it pledges less than the route is worth to it. [10%] is a guess at
   that point; nobody has measured it.
6. **Each route funds its own repairs.** [50%] of a route's pool income buys UNB into open bounties for uncovered sites,
   its own route first once it breaks (Bounties already has `postRepair` and break reports, R8.38). This is the
   bounties' lasting source once Unbrowse's 8% runs down. *(contract)*
7. **A route shows its own use.** Every route shows four numbers, all from sums the contracts already keep: demand (fees
   paid per epoch), yield (pool income per staked UNB), backing (staked UNB over a month of fees) and pass rate. Stakers
   chase yield, and bounties follow stake leaving a route. Pass rate alone still ranks routes (R5.17). *(client, reading
   contract sums)*
8. **Anyone serves, with no bond.** An entry is named by its body's hash (R2.4), and a client checks every body it's
   served against that hash and drops a server whose body doesn't match (R7.19, R7.20). A server can hand out a recipe
   but can't change it, so it needs no bond. Any node that has paid for a recipe may seed it (R7.18), and the server of
   a passed line takes the 5% serving share, as today. *(client; unchanged)*
9. **Fraud costs the cheater's own bond.** An equivocation or leaked-credential proof forfeits the cheater's own bond,
   [25%] to whoever proves it and the rest burned, so reporting your own fraud doesn't pay (papers PR #86 D3).
   Unstaking waits `claims.unbond` (30 epochs), so a cheater can't pull its bond before the proof lands. A break
   forfeits nothing. *(contract)*

## 4. What changes in the code

| Where | Today | Under this design |
|---|---|---|
| `LeanSettlement._claim` | 55% × 70% to the entry's lister, 55% × 30% to `RouteStakes`; all 55% to the lister when no stake counts | All 55% to `RouteStakes`. A pool with no counted stake holds it for the route's stakers to come ([open](#8-open-points)) |
| `Listings.showAndClaim` | The first claim shows the listing and credits the entry to its contributor | The first claim still records who listed the entry, because a bounty pays its builder, but the record earns nothing |
| `Listings.correctCredit` | Earliest root wins; later claims pay the earlier lister | Needed only to settle who built an entry for a bounty, or gone ([open](#8-open-points)) |
| `Bounties` release | The poster's own named call (R8.26) releases the stake to the reporting builder | The named call, and at least [25] distinct payers of the entry, counted by Settlement per entry |
| `Bounties` stakes | Whole units of 1,000 UNB (`UNIT`), one poster each | Also small pledges that stack on a site's bounty, each pledger's rest staked in its own name on release |
| `Bounties.Failure.Moved` | A route fails when its entry moves to an earlier lister | Gone with credit |
| `RouteStakes` pool | Paid to counted stake, vests like a claim | The same, less the repair slice, which goes to open bounties |
| The node, on a miss | Walks the page and keeps the route for itself | Also adds its pledge for the site, posted once the pledges it holds for that site pay for the gas |
| The node, on listing | Signs, roots and spreads the listing | Also stakes [1%] of its balance on the route unless the owner turned it off (a setting next to `bounty auto`) |
| Search and the app | Pass rate and price | Also demand, yield and backing per route |

Nothing changes in serving, the website's escrow, the burn, withholding (half of an earner's pay is bought as UNB
until its bond reaches its base) or vesting.

## 5. Peers that don't move

Settlement is immutable (core #94), so this ships as a new deployment that peers move to by choice. On the current
deployment the entry share keeps paying the credited lister. A node lists, pays and serves on the deployment it runs.

A node moves because the new deployment's routes cover more sites sooner, and because its own stake there earns what
its routes earn. Its pledges and default stake are client defaults: an old client that skips them only fails to get
the routes it needs built.

## 6. Attacks, priced

| Attack | What it costs | What stops it |
|---|---|---|
| Fake demand: pay for your own route | 72% of every fake dollar, even as its only staker | The money is spent for real |
| Fake backing: stake on your own bad route | the stake's yield elsewhere | Fake stake shows as low yield; payers judge by their own calls |
| Junk build: pass once, take the bounty | nothing, without escrow | The release waits for [25] distinct payers |
| Fund your own bounty and claim it | 10% (burn and platform) | It loses money |
| Report your own fraud | the burned share of the forfeit | The burn share stays fixed |
| Stake, then leave before a known break | nothing gained: a break forfeits no stake | Nothing needed |
| Cheat, then unstake before the proof lands | the bond, if the proof is slower than the wait | The unbond wait |
| Copy a route, relist it, dispute its credit | no gain | Nobody owns a route's income |
| Serve a changed recipe | no gain | The client checks the body against its hash and drops the server (R7.19, R7.20) |

## 7. What the model says

calc V37 in papers PR #99 ran every design with the same corrections: first fetches counted in the month they happen,
an outside market of agent browser tasks (about 300M a month now, sized from Browserbase's 35M+ sessions a month and
its peers, growing 3x in a year and slowing to 1.45x), no bait and switch, and misses pledging 10% of the browse cost
in every design. Medians of 200 draws over ten years, at a placeholder $0.01 a fetch:

| Design | Covered, month 60 | Month 120 | Builders' take vs today's design, sold at once / at the month-120 price | UNB, month 120 |
|---|---|---|---|---|
| Today's design with bounties | 75.2% | 91.7% | 1.41x / 1.66x | $92.20 |
| Route token | 75.4% | 91.9% | 1.40x / 1.53x | $92.48 |
| Route coins | 74.7% | 91.0% | 1.10x / 1.06x | $102.87 |
| **Stake routes** | **80.7%** | **92.0%** | **1.30x / 2.08x** | **$126.55** |

- **Stake routes cover more sooner, then level off.** They lead at month 60 in four cases of five: by 5.4 points here,
  3.3 at today's traction, 1.0 with a small market and 0.6 at $0.001 a fetch, and they tie with a large market. By
  month 120 every design is within half a point.
- **UNB is highest under stake routes,** because all route income goes to stake.
- **Builders hold their pay as stake,** so their take depends on how it's valued: slightly below the token's if sold
  all at once, well above it at the month-120 price.
- **Bounties posted on a miss are the lever that matters in every design.** With them, the token adds nothing over
  today's design. Route coins lose: their investors lose money in 94% of draws.

Dollar figures show scale only: §77 sets no price, and contributors set it.

## 8. Open points

- **A pool with no stake.** Today the lister gets all 55% when no stake counts on a route. With no credit, something
  must hold it: [the pool keeps it for the stake to come], or it goes to the route's bounty. The default stake (rule 4)
  means most listed routes have some stake from the start.
- **Who built an entry.** A bounty pays its builder, so the chain still needs to name one per entry. Keep earliest root
  wins and `correctCredit` for that alone, or accept the first claim's lister. A copier can't take a body without
  paying for it, which shows the builder's listing at the first claim, so the risk is small either way.
- **Small pledges.** `Bounties.UNIT` is 1,000 UNB, far above a pledge per miss (about $0.013). Bounties needs pledges
  that stack on a site's bounty and release together, with each pledger's rest kept as its own stake, held in running
  sums the way `RouteStakes` holds stake, not in a loop over pledgers. The node holds its pledges for a site until
  posting them is worth the gas.
- **Where the repair slice goes.** "Its own route first once it breaks, then the uncovered sites in highest demand"
  needs a measure of demand the chain can read. Pledged sums per site are one.
- **Release by named call or by count.** One poster can name its release; thousands of pledgers can't. Pledged bounties
  likely release on the [25]-payer count alone, and a single poster's bounty on its named call plus the count.
- **The unbond wait.** 30 epochs now. calc V34: the wait only needs to be as long as a fraud proof takes to land, and 3
  days instead of 30 would raise UNB's price if stakers price the lock. Its length is a lock, so it's Lewis's call.
- **The numbers.** The repair slice ([50%]), the escrow count ([25]), the pledge default ([10%]) and the default stake
  ([1%]) are proposals. The first two move money and are token numbers.
- **Counsel.** Stake that earns route income still needs the securities question answered.
