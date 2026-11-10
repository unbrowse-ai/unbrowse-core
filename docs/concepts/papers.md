# The papers

The thinking behind Unbrowse is written down in full in the unbrowse-papers repository, and copied into this
repository's [`papers/`](../../papers/README.md). The design changed on 10 November 2026 to **route coins**: each listed
route body has its own coin, traded against UNB, and every passed fetch buys that coin for its payer and stakes it. The
copies in `papers/` are the earlier drafts, from before route coins, until unbrowse-papers PR 105 merges; a CI check
keeps them byte copies of the papers repository, so they change only then. The links below open those copies.

| Paper | Read it for, in the current design |
| --- | --- |
| [*Internal APIs Are All You Need*](../../papers/internal-apis-are-all-you-need.pdf) ([arXiv:2604.00694](https://arxiv.org/abs/2604.00694)) | The case, measured: a site's own internal API answers an agent faster and more reliably than a browser driving the page, and one agent's discovery can serve every other |
| [*Unbrowse in one page*](../../papers/abstract.md) ([PDF](../../papers/abstract.pdf)) | The whole design on a page |
| [*On Indexing the Entire Internet's APIs for Agents*](../../papers/whitepaper.md) ([PDF](../../papers/whitepaper.pdf)) | The whitepaper: the map of the web's internal APIs is a commons that rots as sites change; giving each route body its own coin, bought and staked by every paid fetch, makes a route's users its checkers |
| [*Paying for the Map: The UNB Economy*](../../papers/economy.md) ([PDF](../../papers/economy.pdf)) | The money: USDC fees and their split, route coins and their curve, how a fetch pays stake and then buys, staking and checks, bounties as limit orders, supply and allocation, risks. No bond. The copy here is the earlier draft, *Two Currencies for a Commons* |
| [*Keeping the Map True: Rank, Checks and Serving*](../../papers/selection.md) ([PDF](../../papers/selection.pdf)) | Checks, counted stake, the rank `√(Q·M)` and the pick, breaks and fixes, serving and liveness. The copy here is the earlier draft, subtitled *Selection, Checks and Serving* |
| [*Unbrowse Protocol Specification*](../../papers/protocol.md) ([PDF](../../papers/protocol.pdf)) | Every rule and number. Normative: where a paper and the protocol differ, the protocol wins. In unbrowse-papers it is now `protocol/spec/` with its numbers in `protocol/params.toml`; the copy here is the earlier single file, with requirements R1.x to R11.x and Annex A's parameters |
| [*Mining the Machine Web*](../../papers/mining-the-machine-web.pdf) | The academic version of the design, still on the design before route coins |
| [*Internal APIs Drift*](../../papers/internal-apis-drift.pdf) | Keeping a shared map of first-party routes true as sites change. A draft |

The concept pages cite rules by the names the current spec gives them (R4.1, `coin.split`). Rules that did not change
keep their numbers, so most R-numbers also match the copy here. The economy's rules (the split, the bond, route coins
and bounties) do not.

## How to read them against the code

The papers are the design. Apart from *Internal APIs Are All You Need*, they describe what is proposed, modelled or
measured, and say which.

The code is what runs, and it has not been rebuilt for route coins. The contracts and the node still run the earlier
economy: a five-way fee split (55% contributor, 30% website, 5% platform, 5% serving nodes, 5% burned), an entry bond
filled from claims, and a route pool of UNB stake. Route coins are specified and modelled in Quint
([`unbrowse-settlement/spec/coins/`](../../unbrowse-settlement/spec/coins/README.md)), not built. Where the design and
the code differ, the concept pages say so, each in its closing section, "In the code today":

| Concept | Where the code differs most |
| --- | --- |
| [How it works](how-it-works.md) | no script sandbox for page-computed values; robots rules not honoured while learning |
| [Three parties, one node](the-node.md) | the five-way split, not 65/30/5; settlement keyed by the node's address, not the identity; one identity per node |
| [Routes and the registry](routes-and-registry.md) | listing writes an entry on chain; an entry is one contributor's route, with no coin; credit goes to the first `listEntry`, with no `correctCredit` |
| [Search and ranking](search-and-ranking.md) | words and price only, cheapest first; no rank by coin and stake, no exploration |
| [Payments and UNB](payments-and-unb.md) | the earlier economy: five-way split, entry bond, route pool, fraud court, bounty stakes; no route coins; no capacity |
| [Identity and the vault](identity-and-vault.md) | the node's key is the wallet; the wallet holds a bond, not route coins; no proof of personhood |
| [Decentralised from launch](decentralised.md) | the contracts on chain are the earlier economy's; nothing deployed on Arc mainnet yet |

Requirement by requirement, the earlier spec's status against the code is in [SPEC-STATUS.md](../SPEC-STATUS.md): all
300 numbered rules and Annex A's parameters, each marked built, partly, differs, not built or n/a, with the code it
rests on.
