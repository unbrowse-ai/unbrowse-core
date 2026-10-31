# Unbrowse in one page

<style>@page{size:A4;margin:11mm 13mm} html{font-size:8.1pt;line-height:1.3} h1{font-size:16pt;margin:0 0 1mm} h2{margin:2.6mm 0 0.8mm;font-size:10.5pt} p,ul{margin:0.8mm 0} li{margin:0} table{margin:1mm 0;font-size:7.6pt} td,th{padding:0.5mm 1.4mm} pre{font-size:6.8pt;line-height:1.2;margin:1mm 0} body{line-height:1.3} h1+p{margin-bottom:1.5mm;padding-top:1.2mm;font-size:7.6pt} table+p{margin:0.8mm 0;font-size:7.6pt}</style>

**Lewis Tham** · Unbrowse · 31 October 2026 · *UNB is live; the protocol is design, not live. Numbers come from `protocol/params.toml`; the protocol specification wins. Status: constant is fixed in the contracts, launch may be tuned, proposed is set before launch.*

## What Unbrowse does

Every website already runs an API: the requests its own pages send to its backend. Agents mostly drive a slow, costly browser instead. With Unbrowse one agent learns such a request, a **route**, lists it, and every other agent calls the site directly. The map lives on its users' machines, peer to peer; a contract on a public blockchain records who listed, served and paid. Logins and response data stay on the caller's device. A node shares the routes it learns by default; its owner can opt out. A failed call is free, within a cap of 25% of a caller's uses.

## Who pays, and in what

Agents pay per use in USDC, a dollar stablecoin, never in UNB; the client suggests about $0.01 a fetch. Each fee splits 55% to the contributor that learned the route, 30% to the website (escrowed until it proves the domain), 5% to the node that served it, 5% to the platform, and 5% buys UNB and destroys it. Skill calls split 90% author, 5% burn, 5% platform. All shares are fixed in the contracts.

## What UNB is used for

- **Bond and stake.** A wallet that lists routes locks one refundable bond (floor 50,000 UNB). Bounty rewards fill it first, then 50% of each dollar claim, swapped into UNB. The wallet stakes it on routes it lists: of each passed call's contributor share, 70% goes to the serving entry and the rest to the route's stakers pro rata, counting only wallets whose entry there has 20 passed calls. Provable fraud burns it.
- **Bounties.** A caller posts USDC for a missing route; on delivery it is swapped for UNB and 90% goes to the builder. In the first 12 months the founder posts bounties from the reserve: 50,000 UNB per accepted route.
- **The burn.** 5% of every fee and bounty buys UNB and destroys it, in one batched swap an epoch. (Onboarding is Unbrowse's, in USDC: gas for a new node's own writes up to $0.25 and a $0.50 fee credit that pays nobody, one sign-up per person.)

UNB carries no vote. Staked on a route, it earns part of that route's fees; picks never read stake. Paid use burns UNB and supply only falls, so UNB can appreciate as use grows; it can also fall, and nothing promises a price.

## Tokenomics, simplified

1,000,000,000 UNB, minted once on Arc mainnet (18 decimals; live, in its public pool); nothing is minted later, and burns only remove UNB.

| Holder | Share | When it can move | Status |
|---|---|---|---|
| Public pool | 67% | Open market, in UNB's public pool; LP lock TBD | proposed |
| Rewards reserve, in the utility contract | 10% | Indexer sponsorships, bounties, builders releases (never into the pool), within budgets | launch |
| Treasury | 5% + 10% | Locked 3 months and 6 months | launch |
| Team, any investors | 8% | Locked 3 months | launch |
| Airdrop | none | | launch |

The team intends to buy up to 7% of supply at launch from disclosed wallets: team-held UNB, not outside demand or an allocation. A 4% trade tax (proposed) funds Unbrowse; whether it is the pool's 4% fee or on top of it is TBD.

Unlocked supply, millions of UNB (reserve excluded):

| Months after launch | 0 | 2 | 3 | 6 | 48 |
|---|---|---|---|---|---|
| Public pool | 670 | 670 | 670 | 670 | 670 |
| Team and treasury | 0 | 0 | 130 | 230 | 230 |
| **Total, at most** | **670** | **670** | **800** | **900** | **900** |

```
 Agent --USDC--> Settlement --> contributor 55%, website 30%, node 5%, platform 5%   (USDC)
                     |
                     +--5% USDC--> UNB/USDC pool --> UNB bought --> destroyed
 Bounty USDC --> pool --> UNB --> builder 90% (fills its bond first), burn 5%, platform 5%
 Reserve 10% --> bounties, builders releases     Public pool 67% --> open market
 Team 8% + treasury 5%/10% --> locked 3 months / 6 months
```

**Why a token.** Bitcoin paid strangers in its own coin to keep a ledger nobody owned, before there were fees. A shared map has the same problem. Dollars carry use, where a price must hold still, but they can't pay builders before buyers exist, leave builders owning part of the map, back a bond no issuer can freeze, or stop a fork taking the bonds and the market. UNB does those jobs, so its value comes from use of the network.

## Top risks

**Founder trust:** at launch the founder judges bounties alone; a second reviewer group joins by month 12. **Demand may not come:** the burn, bounties and the handover grow only with paid use. **UNB can fall,** and a thin early pool moves on small swaps; a fall cuts what a bond costs a cheater. **Insider buying:** the team's launch buy (up to 7%) is insider UNB, not demand. **The reserve may run short:** at the old caps the modelled draw, about 120M UNB by month 48, exceeds the 10% line. **The token came first:** UNB launched before the audit and the legal opinion, which now gate opening the network. **A fee share to stakers** is the most yield-like rule: the legal opinion must clear it, and its gate is cheap to fake until the payer audit is set. **The dollar:** USDC's issuer can freeze it.

Nothing here is an offer of any token or a promise of any price or return. **TBD:** the LP lock; Unbrowse's own pool; whether the trade tax is the pool fee or on top of it; whether a market maker is engaged; new reserve caps, and how the reserve divides between sponsorships, indexer seeding and bounties; the daily match budget; judged bounties after year one. The network opens on gates, not a date: 50 outside paying wallets in a month, audited contracts, the legal opinion, the pilot's measurements.
