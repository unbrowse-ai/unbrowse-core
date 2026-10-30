# Unbrowse in one page

<style>@page{size:A4;margin:11mm 13mm} html{font-size:8.1pt;line-height:1.3} h1{font-size:16pt;margin:0 0 1mm} h2{margin:2.6mm 0 0.8mm;font-size:10.5pt} p,ul{margin:0.8mm 0} li{margin:0} table{margin:1mm 0;font-size:7.6pt} td,th{padding:0.5mm 1.4mm} pre{font-size:6.8pt;line-height:1.2;margin:1mm 0} body{line-height:1.3} h1+p{margin-bottom:1.5mm;padding-top:1.2mm;font-size:7.6pt} table+p{margin:0.8mm 0;font-size:7.6pt}</style>

**Lewis Tham** · Unbrowse · 29 October 2026 · *Design, not live. Numbers come from `protocol/params.toml`; the protocol specification wins. Status: constant is fixed in the contracts, launch may be tuned, proposed is set before launch.*

## What Unbrowse does

Every website already runs an API: the requests its own pages send to its backend. Agents mostly drive a slow, costly browser instead. With Unbrowse one agent learns such a request, a **route**, lists it, and every other agent calls the site directly. The map lives on its users' machines, peer to peer; a contract on a public blockchain records who listed, served and paid. Logins and response data stay on the caller's device.

## Who pays, and in what

Agents pay per use in USDC, a dollar stablecoin, never in UNB; the client suggests about $0.01 a fetch. Each fee splits 55% to the contributor that learned the route, 30% to the website (escrowed until it proves the domain), 5% to the node that served it, 5% to the platform, and 5% buys UNB and destroys it. Skill calls split 90% author, 5% burn, 5% platform. All shares are fixed in the contracts.

## What UNB is used for

- **Bond.** A wallet that lists routes locks one refundable bond (floor 50,000 UNB). Bounty rewards fill it first, then 50% of each dollar claim, swapped into UNB. Provable fraud burns it.
- **Bounties.** A caller posts USDC for a missing route; on delivery it is swapped for UNB and 90% goes to the builder. In the first 12 months the founder posts bounties from the reserve: 50,000 UNB per accepted route.
- **Onboarding and the burn.** The reserve pays newcomers' first writes and trial credits. 5% of every fee and bounty buys UNB and destroys it.

UNB carries no vote. Holding it is how a wallet stakes, and each wallet's bond grows with the fees it earns. Paid use burns UNB and supply only falls, so UNB can appreciate as use grows; it can also fall, and nothing promises a price.

## Tokenomics, simplified

1,000,000,000 UNB, minted once; nothing is minted later, and burns only remove UNB.

| Holder | Share | When it can move | Status |
|---|---|---|---|
| Public launch pool | 67% | At launch, on the Argus launchpad; LP lock TBD | proposed |
| Rewards reserve, in the utility contract | 10% | Indexer sponsorships, bounties, builders releases (never into the pool) and onboarding, within budgets | launch |
| Treasury | 5% + 10% | Locked 3 months and 6 months | launch |
| Team, any investors | 8% | Locked 3 months | launch |
| Airdrop | none | | launch |

The team intends to buy up to 7% of supply at launch from disclosed wallets: team-held UNB, not outside demand or an allocation. A 4% trade tax (proposed) funds Unbrowse.

Unlocked supply, millions of UNB (reserve excluded):

| Months after launch | 0 | 2 | 3 | 6 | 48 |
|---|---|---|---|---|---|
| Public launch pool | 670 | 670 | 670 | 670 | 670 |
| Team and treasury | 0 | 0 | 130 | 230 | 230 |
| **Total, at most** | **670** | **670** | **800** | **900** | **900** |

```
 Agent --USDC--> Settlement --> contributor 55%, website 30%, node 5%, platform 5%   (USDC)
                     |
                     +--5% USDC--> UNB/USDC pool --> UNB bought --> destroyed
 Bounty USDC --> pool --> UNB --> builder 90% (fills its bond first), burn 5%, platform 5%
 Reserve 10% --> bounties, builders releases, onboarding     Public pool 67% --> open market at launch
 Team 8% + treasury 5%/10% --> locked 3 months / 6 months
```

**Why a token.** Bitcoin paid strangers in its own coin to keep a ledger nobody owned, before there were fees. A shared map has the same problem. Dollars carry use, where a price must hold still, but they can't pay builders before buyers exist, leave builders owning part of the map, back a bond no issuer can freeze, or stop a fork taking the bonds and the market. UNB does those jobs, so its value comes from use of the network.

## Top risks

**Founder trust:** at launch the founder judges bounties alone; a second reviewer group joins by month 12. **Demand may not come:** the burn, bounties and the handover grow only with paid use. **UNB can fall,** and a thin early pool moves on small swaps; a fall cuts what a bond costs a cheater. **Insider buying:** the team's launch buy (up to 7%) is insider UNB, not demand. **Legal and the dollar:** a legal opinion is a gate before the token; USDC's issuer can freeze it.

Nothing here is an offer of any token or a promise of any price or return. **TBD:** the LP lock; Unbrowse's own pool; new reserve caps; UNB's decimals; the daily match budget; judged bounties after year one. The token launches on gates, not a date: 50 outside paying wallets in a month, audited contracts, the legal opinion, the pilot's measurements.
