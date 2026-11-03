# Unbrowse in one page

<style>@page{size:A4;margin:11mm 13mm} html{font-size:8.1pt;line-height:1.3} h1{font-size:16pt;margin:0 0 1mm} h2{margin:2.6mm 0 0.8mm;font-size:10.5pt} p,ul{margin:0.8mm 0} li{margin:0} table{margin:1mm 0;font-size:7.6pt} td,th{padding:0.5mm 1.4mm} pre{font-size:6.8pt;line-height:1.2;margin:1mm 0} body{line-height:1.3} h1+p{margin-bottom:1.5mm;padding-top:1.2mm;font-size:7.6pt} table+p{margin:0.8mm 0;font-size:7.6pt}</style>

**Lewis Tham** · Unbrowse · 31 October 2026 · *UNB is live; the network is not open yet. Numbers come from `protocol/params.toml`; the protocol specification wins. Status: constant is fixed in the contracts, launch may be tuned, proposed is set before launch.*

## What Unbrowse does

Every website already runs an API: the requests its own pages send to its backend. Agents mostly drive a slow, costly browser instead. With Unbrowse one agent learns such a request, a **route**, lists it, and every other agent calls the site directly. The map lives on its users' machines, peer to peer: each recipe is named by its hash, anyone who paid for it may serve it, and callers check the bytes, so nobody hosts the map and builders are paid whoever serves. A contract on a public blockchain records who listed, served and paid. Logins and response data stay on the caller's device. Use starts local, with no account and nothing leaving the machine; signing in with an email, Google or a wallet joins the network with USDC alone, and from then a node shares the routes it learns by default unless its owner opts out. Earning is a switch. A failed call is free, within a cap of 25% of a caller's uses.

## Who pays, and in what

Agents pay per use in USDC, a dollar stablecoin, never in UNB, at a price each contributor sets and competition pushes down; the only floor is $0.000001. Each fee splits 55% to the contributor that learned the route, 30% to the website (escrowed until it proves the domain), 5% to the node that served it, 5% to the platform, and 5% buys UNB and destroys it. Skill calls split 90% author, 5% burn, 5% platform. All shares are fixed in the contracts.

## What UNB is used for

<<<<<<< HEAD
- **Bond and stake.** A wallet that lists routes has one refundable bond: exactly the UNB it has staked on routes, starting at zero, with no price or floor. The builder's part of a bounty and 50% of each dollar claim, swapped into UNB, are staked on their routes; the wallet adds top-ups and any UNB delegated to it, on any route. A fake identity has no stake, so it earns nothing from route pools and backs nothing. Of each passed call's contributor share, 70% goes to the serving entry and the rest to the route's verifiers pro rata, counting stake only while its wallet served someone else's call on the route, or paid another's entry there, in the last 4 epochs. Provable fraud burns the bond, less 25% to whoever proves it first, and up to 10 times that bond from stakers who checked through the bad entry; a leaked credential is proven in zero knowledge, without revealing it, and costs only the leaker's bond. Stake earns only by paying to check a route, each check vouching for one exact recipe hash, so capital earns by doing work, and quiet routes, whose pools can't pay for checks, stay with their builders.
- **Bounties.** Any UNB holder stakes a bounty on a route that doesn't exist yet ("index facebook"), in multiples of 1,000 UNB, with no fee and no deadline. A builder reports a route; the stake releases only on the poster's own paid call to the entry at the route's fee whose signed line names that stake and that report, so there is no judge and faked calls gain nothing. On release 50% goes to the builder (staked on the route as its bond), of which 5% of the stake is burned and 5% goes to the platform; the rest stays staked on the route in the poster's name and earns like any stake. A poster has 30 epochs to make that call or decline a report, and one call declines them all; silence burns its stake. Withdrawing waits 30 epochs. There is no reserve bounty pool: the founder posts from its own UNB, like anyone.
=======
- **Bond and stake.** A wallet that lists routes locks one refundable bond, sized competitively by join pressure with no fixed floor or opening price (`bond.open`, `bond.floor` and `bond.resize` retired). Bounty UNB fills it first, then 50% of each dollar claim, swapped into UNB. The wallet stakes it, with any UNB delegated to it, on any route: of each passed call's contributor share, 70% goes to the serving entry and the rest to the route's verifiers pro rata, counting stake only while its wallet served someone else's call on the route, or paid another's entry there, in the last 4 epochs. Provable fraud burns the bond, less 25% to whoever proves it first, and up to 10 times that bond from stakers who checked through the bad entry; a leaked credential is proven in zero knowledge, without revealing it, and costs only the leaker's bond. Stake earns only by paying to check a route, each check vouching for one exact recipe hash, so capital earns by doing work, and quiet routes, whose pools can't pay for checks, stay with their builders.
- **Bounties.** Any UNB holder stakes a bounty on a route that doesn't exist yet ("index facebook"), in multiples of 1,000 UNB, with no fee and no deadline. A builder reports a route; the stake releases only on the poster's own paid call to the entry at the route's fee whose signed line names that stake and that report, so there is no judge and faked calls gain nothing. On release 50% goes to the builder (filling its bond first), of which 5% of the stake is burned and 5% goes to the platform; the rest stays staked on the route in the poster's name and earns like any stake. A poster has 30 epochs to make that call or decline a report, and one call declines them all; silence burns its stake. Withdrawing waits 30 epochs. There is no reserve bounty pool: the founder posts from its own UNB, like anyone.
>>>>>>> origin/staging
- **The burn.** 5% of every fee buys UNB and destroys it, in one batched swap an epoch. (No one subsidises a start: payers already hold USDC, which is also Arc's gas, and an earner needs a few cents once for its identity.)

UNB carries no vote. Staked on a route its wallet keeps checking, it earns part of that route's fees; picks never read stake. Paid use burns UNB and supply only falls, so UNB can appreciate as use grows; it can also fall, and nothing promises a price.

## Tokenomics, simplified

1,000,000,000 UNB, minted once on Arc mainnet (18 decimals; live, in its public pool); nothing is minted later, and burns only remove UNB.

| Holder | Share | When it can move | Status |
|---|---|---|---|
| Public pool | 67% | Open market, in UNB's public pool; LP lock TBD | proposed |
| Rewards reserve, in the utility contract | 10% | Listing roots; pays no bounty; its remaining job is TBD (never into the pool) | launch |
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
                     |          contributor share: 70% to the serving entry, the rest to the route's pool (its verifiers)
                     +--5% USDC--> UNB/USDC pool --> UNB bought --> destroyed
 Bounty stake (UNB) --> builder 50% (staked on the route as its bond; burn 5%, platform 5% out of it), rest staked on the route for the poster
 Reserve 10% --> listing roots (role TBD)     Public pool 67% --> open market
 Team 8% + treasury 5%/10% --> locked 3 months / 6 months
```

**Why a token.** Bitcoin paid strangers in its own coin to keep a ledger nobody owned, before there were fees. A shared map has the same problem. Dollars carry use, where a price must hold still, but they can't pay builders before buyers exist, leave builders owning part of the map, back a bond no issuer can freeze, or stop a fork taking the bonds and the market. UNB does those jobs, so its value comes from use of the network.

## Top risks

**Founder trust:** the founder's wallet may hold bounty stakes across many routes, on the same terms as anyone's; nobody judges bounties. **Demand may not come:** the burn, bounties and the handover grow only with paid use. **UNB can fall,** and a thin early pool moves on small swaps; a fall cuts what a bond costs a cheater. **Insider buying:** the team's launch buy (up to 7%) is insider UNB, not demand. **The token came first:** UNB launched before the audit and the legal opinion, which now gate opening the network. **A fee share to verifiers** is the most yield-like rule, and checks cost verifiers fees. **The dollar:** USDC's issuer can freeze it.

Nothing here is an offer of any token or a promise of any price or return. **TBD:** the LP lock; Unbrowse's own pool; whether the trade tax is the pool fee or on top of it; whether a market maker is engaged; what the reserve does now it pays no bounty, or its removal. The network opens on three gates, not a date: audited contracts, the legal opinion, the pilot's measurements.
