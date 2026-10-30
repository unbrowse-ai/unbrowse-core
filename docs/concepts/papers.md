# The papers

The thinking behind Unbrowse is written down in full, in the repository's [`papers/`](../../papers/README.md). Each paper
written here has its Markdown beside its PDF.

| Paper | Read it for |
| --- | --- |
| [*Internal APIs Are All You Need*](../../papers/internal-apis-are-all-you-need.pdf) ([arXiv:2604.00694](https://arxiv.org/abs/2604.00694)) | The case, measured: a site's own internal API answers an agent faster and more reliably than a browser driving the page, and one agent's discovery can serve every other |
| [*Unbrowse in one page*](../../papers/abstract.md) ([PDF](../../papers/abstract.pdf)) | The whole design on a page |
| [*On Indexing the Entire Internet's APIs for Agents*](../../papers/whitepaper.md) ([PDF](../../papers/whitepaper.pdf)) | The whitepaper: the map of the web's internal APIs as a commons, and the rules that keep it |
| [*Two Currencies for a Commons*](../../papers/economy.md) ([PDF](../../papers/economy.pdf)) | The money: dollars for each use, UNB for growth and the bond |
| [*Keeping the Map True*](../../papers/selection.md) ([PDF](../../papers/selection.pdf)) | Ranking a route's entries, serving them, and checking them without raters |
| [*Unbrowse Protocol Specification*](../../papers/protocol.md) ([PDF](../../papers/protocol.pdf)) | Every rule and number, as numbered requirements (R1.x to R11.x) and Annex A's parameters. Normative: where a paper and the protocol differ, the protocol wins |
| [*Mining the Machine Web*](../../papers/mining-the-machine-web.pdf) | The academic version of the design |
| [*Internal APIs Drift*](../../papers/internal-apis-drift.pdf) | Keeping a shared map of first-party routes true as sites change. A draft |

## How to read them against the code

The papers are the design, dated 29 October 2026. Apart from *Internal APIs Are All You Need*, they describe what is
proposed, modelled or measured, and say which. They are kept here unchanged.

The code is what runs. Where they differ, the concept pages say so, each in its closing section, "In the code today":

| Concept | Where the code differs most |
| --- | --- |
| [How it works](how-it-works.md) | no script sandbox for page-computed values; robots rules not honoured while learning |
| [Three parties, one node](the-node.md) | Settlement keyed by the node's address, not the identity; one identity per node |
| [Routes and the registry](routes-and-registry.md) | listing writes an entry on chain; an entry is one contributor's route; credit goes to the first `listEntry`, with no `correctCredit` |
| [Search and ranking](search-and-ranking.md) | words and price only, cheapest first; no ratings, reputation, default entry or exploration |
| [Payments and UNB](payments-and-unb.md) | failed uses pay nothing for anyone, with no refund right; the sponsored start pays gas only, no trial credit; burn per claim; no capacity, forfeit, bounties or partner bonds |
| [Identity and the vault](identity-and-vault.md) | the node's key is the wallet; no owner confirmation for fees; no proof of personhood |
| [Decentralised from launch](decentralised.md) | an admin binds domains and the platform can replace the pool; the start runs through a sponsor; nothing deployed on Arc yet |

Requirement by requirement, the spec's status against the code is in [SPEC-STATUS.md](../SPEC-STATUS.md): all 300
numbered rules and Annex A's parameters, each marked built, partly, differs, not built or n/a, with the code it rests on.
