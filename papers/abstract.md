# Unbrowse in one page

<style>@page{size:A4;margin:11mm 13mm} html{font-size:8.1pt;line-height:1.3} h1{font-size:16pt;margin:0 0 1mm} h2{margin:2.6mm 0 0.8mm;font-size:10.5pt} p,ul{margin:0.8mm 0} li{margin:0} table{margin:1mm 0;font-size:7.6pt} td,th{padding:0.5mm 1.4mm} pre{font-size:6.8pt;line-height:1.2;margin:1mm 0} body{line-height:1.3} h1+p{margin-bottom:1.5mm;padding-top:1.2mm;font-size:7.6pt} table+p{margin:0.8mm 0;font-size:7.6pt}</style>

**Lewis Tham** · Unbrowse · 31 October 2026 · *UNB is live; the network is not open yet. Numbers come from `protocol/params.toml`; the protocol specification wins. Status: constant is fixed in the contracts, launch may be tuned, proposed is set before launch.*

## What Unbrowse does

Every website already runs an API: the requests its own pages send to its backend. Agents mostly drive a slow, costly browser instead. With Unbrowse one agent learns such a request, a **route**, lists it, and every other agent calls the site directly. The map lives on its users' machines, peer to peer: each recipe is named by its hash, anyone who paid for it may serve it, and callers check the bytes, so nobody hosts the map and builders are paid whoever serves. A contract on a public blockchain records who listed, served and paid. Logins and response data stay on the caller's device. Use starts local, with no account and nothing leaving the machine; signing in with an email, Google or a wallet joins the network with USDC alone, and from then a node shares the routes it learns by default unless its owner opts out. Earning is a switch. A failed call is free, within a cap of {{refund.max_fail_rate}} of a caller's uses.

## Who pays, and in what

Agents pay per use in USDC, a dollar stablecoin, never in UNB, at a price each contributor sets and competition pushes down; the only floor is {{fees.smallest_unit}}. Each fee splits {{fees.contributor}} to the contributor that learned the route, {{fees.website}} to the website (escrowed until it proves the domain), {{fees.server}} to the node that served it, {{fees.platform}} to the platform, and {{fees.burn}} buys UNB and destroys it. Skill calls split {{fees.skill_author}} author, {{fees.skill_burn}} burn, {{fees.skill_platform}} platform. All shares are fixed in the contracts.

## What UNB is used for

- **Bond and stake.** A wallet that lists routes has one refundable bond: exactly the UNB it has staked on routes, starting at zero, with no price or floor. The builder's part of a bounty and {{bond.withheld_share}} of each dollar claim, swapped into UNB, are staked on their routes; the wallet may add top-ups, on any route. A fake identity has no stake, so it earns nothing from route pools and backs nothing. Of each passed call's contributor share, {{route_pool.entry_share}} goes to the serving entry and the rest to the route's verifiers pro rata, counting stake only while its wallet served someone else's call on the route, or paid another's entry there as a side effect of using or serving it. Provable fraud burns the bond, less {{fraud.reporter_share}} to whoever proves it first, and up to {{fraud.backing_cap}} times that bond from stakers who checked through the bad entry; a leaked credential is proven in zero knowledge, without revealing it, and costs only the leaker's bond. Stake earns only by paying to check a route, each check vouching for one exact recipe hash, so capital earns by doing work, and quiet routes, whose pools can't pay for checks, stay with their builders.
- **Bounties.** Any UNB holder stakes a bounty on a route that doesn't exist yet ("index facebook"), in multiples of {{bounty.minimum}}, with no fee and no deadline. A builder reports a route; the stake releases only on the poster's own paid call to the entry at the route's fee whose signed line names that stake and that report, so there is no judge and faked calls gain nothing. On release {{bounty.builder_share}} goes to the builder (staked on the route as its bond), of which {{bounty.burn}} of the stake is burned and {{bounty.platform}} goes to the platform; the rest stays staked on the route in the poster's name and earns like any stake. A poster has {{bounty.respond_window}} to make that call or decline a report, and one call declines them all; silence burns its stake. Withdrawing waits {{claims.unbond}}. There is no reserve bounty pool: the founder posts from its own UNB, like anyone.
- **The burn.** {{fees.burn}} of every fee buys UNB and destroys it, in one batched swap an epoch. (No one subsidises a start: payers already hold USDC, which is also Arc's gas, and an earner needs a few cents once for its identity.)

UNB carries no vote. Staked on a route its wallet has checked by use or serving, it earns part of that route's fees; picks never read stake. Paid use burns UNB and supply only falls, so UNB can appreciate as use grows; it can also fall, and nothing promises a price.

## Tokenomics, simplified

{{supply.total}}, minted once on Arc mainnet ({{supply.decimals:n}} decimals; live, in its public pool); nothing is minted later, and burns only remove UNB.

| Holder | Share | When it can move | Status |
|---|---|---|---|
| Public pool | {{allocation.public_pool}} | Open market, in UNB's public pool; LP lock TBD | {{allocation.public_pool:status}} |
| Rewards reserve, in the utility contract | {{allocation.reserve}} | Listing roots; pays no bounty; its remaining job is TBD (never into the pool) | {{allocation.reserve:status}} |
| Treasury | {{allocation.treasury_1}} + {{allocation.treasury_2}} | Locked {{vesting.lock_short}} and {{vesting.lock_long}} | {{allocation.treasury_1:status}} |
| Team, any investors | {{allocation.team}} | Locked {{vesting.lock_short}} | {{allocation.team:status}} |
| Airdrop | none | | {{allocation.airdrop:status}} |

The team intends to buy up to {{allocation.team_launch_buy_max}} of supply at launch from disclosed wallets: team-held UNB, not outside demand or an allocation. A {{pool.trade_tax}} trade tax ({{pool.trade_tax:status}}) funds Unbrowse; whether it is the pool's {{pool.fee}} fee or on top of it is TBD.

Unlocked supply, millions of UNB (reserve excluded):

| Months after launch | 0 | 2 | 3 | 6 | 48 |
|---|---|---|---|---|---|
| Public pool | 670 | 670 | 670 | 670 | 670 |
| Team and treasury | 0 | 0 | 130 | 230 | 230 |
| **Total, at most** | **670** | **670** | **800** | **900** | **900** |

```
 Agent --USDC--> Settlement --> contributor {{fees.contributor}}, website {{fees.website}}, node {{fees.server}}, platform {{fees.platform}}   (USDC)
                     |          contributor share: {{route_pool.entry_share}} to the serving entry, the rest to the route's pool (its verifiers)
                     +--{{fees.burn}} USDC--> UNB/USDC pool --> UNB bought --> destroyed
 Bounty stake (UNB) --> builder {{bounty.builder_share}} (staked on the route as its bond; burn {{bounty.burn}}, platform {{bounty.platform}} out of it), rest staked on the route for the poster
 Reserve {{allocation.reserve}} --> listing roots (role TBD)     Public pool {{allocation.public_pool}} --> open market
 Team {{allocation.team}} + treasury {{allocation.treasury_1}}/{{allocation.treasury_2}} --> locked {{vesting.lock_short}} / {{vesting.lock_long}}
```

**Why a token.** Bitcoin paid strangers in its own coin to keep a ledger nobody owned, before there were fees. A shared map has the same problem. Dollars carry use, where a price must hold still, but they can't pay builders before buyers exist, leave builders owning part of the map, back a bond no issuer can freeze, or stop a fork taking the bonds and the market. UNB does those jobs, so its value comes from use of the network.

## Top risks

**Founder trust:** the founder's wallet may hold bounty stakes across many routes, on the same terms as anyone's; nobody judges bounties. **Demand may not come:** the burn, bounties and the handover grow only with paid use. **UNB can fall,** and a thin early pool moves on small swaps; a fall cuts what a bond costs a cheater. **Insider buying:** the team's launch buy (up to {{allocation.team_launch_buy_max}}) is insider UNB, not demand. **The token came first:** UNB launched before the audit and the legal opinion, which now gate opening the network. **A fee share to verifiers** is the most yield-like rule, and checks cost verifiers fees. **The dollar:** USDC's issuer can freeze it.

Nothing here is an offer of any token or a promise of any price or return. **TBD:** the LP lock; Unbrowse's own pool; whether the trade tax is the pool fee or on top of it; whether a market maker is engaged; what the reserve does now it pays no bounty, or its removal. The network opens on three gates, not a date: audited contracts, the legal opinion, the pilot's measurements.
