# Papers

The design behind Unbrowse, as PDF and, for the papers written here, Markdown.

| Paper | What it covers |
|---|---|
| [*Internal APIs Are All You Need*](internal-apis-are-all-you-need.pdf) ([arXiv:2604.00694](https://arxiv.org/abs/2604.00694)) | The case: a site's own internal API answers an agent faster and more reliably than a browser driving the page, and one agent's discovery can serve every other |
| [*Unbrowse in one page*](abstract.pdf) ([Markdown](abstract.md)) | The whole design on one page |
| [*On Indexing the Entire Internet's APIs for Agents*](whitepaper.pdf) ([Markdown](whitepaper.md)) | The whitepaper: the map of the web's internal APIs as a commons, and the rules that keep it |
| [*Two Currencies for a Commons*](economy.pdf) ([Markdown](economy.md)) | The economy: paying for use in dollars, paying for growth in UNB, the bond |
| [*Keeping the Map True*](selection.pdf) ([Markdown](selection.md)) | Selection: ranking a route's entries, serving them, and checking them without raters |
| [*Unbrowse Protocol Specification*](protocol.pdf) ([Markdown](protocol.md)) | Every rule and number. Normative: where a paper and the protocol differ, the protocol wins |
| [*Mining the Machine Web*](mining-the-machine-web.pdf) | The academic version of the design |
| [*Internal APIs Drift*](internal-apis-drift.pdf) | Keeping a shared map of first-party routes true as sites change (draft) |

Every file here except *Internal APIs Are All You Need* is a byte copy of unbrowse-papers' built output, with the
numbers filled in from its `protocol/params.toml` (copied here as [`params.toml`](params.toml)). [`SOURCE.json`](SOURCE.json)
names the papers commit and each file's hash. Never edit a copy: change the papers, then run
`python3 -I papers/sync.py sync <unbrowse-papers checkout>`. CI runs `python3 -I papers/sync.py check`, which fails on a
hand edit; `check --upstream <checkout>` also fails when the copies are behind `staging`.
`python3 -I papers/params_check.py` checks that every number the code hard-codes equals `params.toml`
([`params-map.json`](params-map.json) says where each lives, and lists the keys code has no value for and why).

The copies come from `staging` at the commit in `SOURCE.json` (3993585, 4 November 2026), through spec §90: no sponsor
or faucet (§76), no suggested price (§77), no ratings (§78), no relayer and no pay on fetch (§79), bounties as bounty
stakes (§80), domains proven by HTTP witnesses (§81), change notices and serving budgets (§82), an escrow wait of 14
epochs (§83), bounty release by the poster's own named call (§84), a bond that is stake only, from zero, with no
global price (§85), a node that joins on its own wallet (§86), a witness that names the wrong wallet losing part of its
deposit (§87, proposed), the node's bounty steps on by default (§88), no delegation (§89), and bounties in the first
contract deployment, built as §84 says (§90). The *Mining the Machine Web* PDF was built on 1 November, before §83 to §90.

*Internal APIs Drift* is a draft and still gives the old four-way fee split, 60% to the contributor (pages 5, 9 and 11).
The split is 55% contributor, 30% website, 5% node, 5% platform, 5% burned (spec §47.2): that is what the contracts do
and what the other papers say. It changes in unbrowse-papers, as every copy here does.

The papers are the design and the protocol is normative. [Spec status](../docs/SPEC-STATUS.md) records, rule by rule,
what this repository's code does about each rule, and every place where it doesn't yet follow the protocol.

## Licence

The papers are © Lewis Tham and their co-authors. *Internal APIs Are All You Need* is also on arXiv under the licence
shown there.
