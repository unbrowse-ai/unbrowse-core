# How the papers are structured, and why

Owner, 29 October 2026: "the papers aren't structured well enough. Think of what technical people and investors want to see. Put what the token is used for, and the tokenomics simplified, as an abstract on top." We read the papers and docs in the table at the end on 29 October 2026 and took the structure from them.

## (a) What an engineer expects

1. **Problem.** What fails today, with a number. Bitcoin's introduction is one page on the cost of trusted third parties [1].
2. **Model.** The objects, roles and assumptions, before any mechanism. Filecoin defines a decentralised storage network in §2 before it builds one [4]; LazyLedger has a "Model" section [12]; the Yellow Paper fixes conventions before its first formula [3].
3. **Mechanism.** One mechanism per section: Bitcoin's twelve sections each do one job [1]. Core ideas come first and implementation last, as in Uniswap v3 [10].
4. **Security and threat model.** Who the attacker is and what it may do. Chainlink 2.0 puts "Security Model and Goals" at §2 [9]; Livepeer gives attacks their own section [7].
5. **Evaluation.** The numbers in one place, each labelled. Bitcoin keeps its math in one "Calculations" section [1].
6. **Limits.** What is not solved. Filecoin ends on future work [4], LazyLedger on discussion [12].

Constants and long tables go to appendices: the Yellow Paper's fee schedule is Appendix G [3], Livepeer's parameters are in an appendix [7].

## (b) What an investor expects

1. **What it is**, in two sentences.
2. **Who pays**, in what currency, for what.
3. **What the token does**, one line per use. The Graph names each role with how it earns ("Indexers (Earn GRT)") [8]; Celestia's TIA page lists the token's roles one short section each [13].
4. **Supply and allocation**, as a table, with unlocks. Celestia lists the genesis allocation with its unlocks [13]; Helium's token page leads with max supply [6].
5. **Value flow**: where fees go, what burns, what mints. Helium's "Burn and Mint" and "Net Emissions" [6]; The Graph's "Burning & Issuance" [8].
6. **Risks**, in plain words.

The investor reads this first and may read nothing else. Filecoin's abstract names its token and who earns and spends it by the second paragraph [4].

## (c) What we chose

| Choice | Where | From |
|---|---|---|
| A one-page summary answering the investor's six questions in order, with a fee table, an allocation table and one flow diagram | `abstract.md` | Celestia's "TIA at a glance" table, then a section per role [13]; The Graph's role lines [8]; Helium's supply and burn [6] |
| A 5–8 sentence "UNB in brief" block above each paper's abstract | `whitepaper.md`, `economy.md` | Filecoin naming the token in its abstract [4] |
| A one-sentence map of the sections at the end of each introduction | both papers | Solana's "Outline" section [14]; the feature list in Uniswap v3's introduction [10] |
| Whitepaper order: problem, model, storage, five mechanism sections, governance, threat model, evaluation, limits | `whitepaper.md` | (a) above: Bitcoin [1], Filecoin [4], Chainlink 2.0 [9] |
| The token after the mechanisms, never before | whitepaper §7 | Bitcoin's incentive after the network rules [1]; The Graph's token economics after design [8] |
| Governance after the mechanisms, so its table points back to rules already introduced | whitepaper §9 | Ethereum.org's habit of listing prerequisites before a page leans on them [16] |
| Measured, modelled and proved results in one table, each with its appendix | whitepaper §11 | Bitcoin's "Calculations" [1] |
| Economy order: who pays (2–5), what UNB does (6–10), supply (11–13), value flow (14–15), risks (16–17) | `economy.md` | (b) above: Celestia [13], The Graph [8], Helium [6] |
| Every number in one normative file, filled into the papers | `protocol/params.toml` | The Yellow Paper beside the whitepaper [3] |
| A status line on every paper ("Design, not live") | all papers | Ethereum.org's "Before you read" box on the whitepaper [2] |
| The README routes by what the reader wants, not by file | `README.md` | Stripe's docs start from the job, not the product list [15]; Uniswap's docs offer task cards, then audience cards [17] |

The selection paper (`selection.md`) keeps its structure: it already runs problem, mechanisms, attacks and limits.

## Sources

| # | Source | Link | Read for |
|---|---|---|---|
| 1 | Bitcoin (2008) | [bitcoin.org/bitcoin.pdf](https://bitcoin.org/bitcoin.pdf) | one mechanism per section; incentive mid-paper; "Calculations" |
| 2 | Ethereum whitepaper | [ethereum.org/en/whitepaper](https://ethereum.org/en/whitepaper/) | "Before you read" box; issuance under "Miscellanea" |
| 3 | Ethereum Yellow Paper | [ethereum.github.io/yellowpaper/paper.pdf](https://ethereum.github.io/yellowpaper/paper.pdf) | conventions first; constants in appendices |
| 4 | Filecoin (2017) | [filecoin.io/filecoin.pdf](https://filecoin.io/filecoin.pdf) | definition before construction; token in the abstract; future work |
| 5 | Arweave yellow paper | [arweave.org/yellow-paper.pdf](https://www.arweave.org/yellow-paper.pdf) | "Key Contributions" early; token economy inside mechanism design |
| 6 | Helium docs, tokens | [docs.helium.com/tokens](https://docs.helium.com/tokens/) | max supply, burn and mint, net emissions. The 2018 whitepaper did not load on 29 Oct and is not used. |
| 7 | Livepeer whitepaper | [github.com/livepeer/wiki](https://github.com/livepeer/wiki/blob/master/WHITEPAPER.md) | attacks section; parameters in an appendix |
| 8 | The Graph whitepaper and tokenomics | [whitepaper](https://raw.githubusercontent.com/graphprotocol/research/master/papers/whitepaper/the-graph-whitepaper.pdf) · [tokenomics](https://thegraph.com/docs/en/resources/tokenomics/) | token economics after design; one line per role |
| 9 | Chainlink 2.0 | [research.chain.link/whitepaper-v2.pdf](https://research.chain.link/whitepaper-v2.pdf) | security model at §2; abstract as a numbered roadmap; economics near the end |
| 10 | Uniswap v3 Core | [app.uniswap.org/whitepaper-v3.pdf](https://app.uniswap.org/whitepaper-v3.pdf) | core idea first, implementation last; no token |
| 11 | EigenLayer and EIGEN whitepapers | [docs.eigencloud.xyz](https://docs.eigencloud.xyz/eigenlayer/concepts/whitepaper) | returned 403 on 29 Oct; not read, not used |
| 12 | LazyLedger (Celestia) | [arxiv.org/abs/1905.09274](https://arxiv.org/abs/1905.09274) | a "Model" section; ends on discussion |
| 13 | Celestia TIA docs | [overview](https://docs.celestia.org/learn/TIA/overview/) · [supply](https://docs.celestia.org/learn/TIA/staking-governance-supply/) | summary table, then one section per role; allocation with unlocks |
| 14 | Solana whitepaper | [github copy, v0.8.14](https://raw.githubusercontent.com/solana-labs/whitepaper/master/solana-whitepaper-en.pdf) | an "Outline" section after the introduction (solana.com returned 429) |
| 15 | Stripe docs | [docs.stripe.com](https://docs.stripe.com/) | start from the job; variants per integration path |
| 16 | Ethereum.org developer docs | [ethereum.org/en/developers/docs](https://ethereum.org/en/developers/docs/) | "Pick a starting point"; prerequisites on each page |
| 17 | Uniswap docs | [developers.uniswap.org](https://developers.uniswap.org/) | task cards, then audience cards (docs.uniswap.org redirects here) |
