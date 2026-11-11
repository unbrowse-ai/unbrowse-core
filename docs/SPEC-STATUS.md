# Spec status

> **Status, 11 November 2026.** This page describes the contracts and node as they are built and deployed: the
> five-way fee split, the entry bond and the route pool. A route-coin design is proposed to replace that economy
> (unbrowse-papers PR 105; modelled in Quint in [`unbrowse-settlement/spec/coins/`](../unbrowse-settlement/spec/coins/README.md)).
> It is not adopted and nothing here implements it. `papers/` in this repository is a copy of the papers as merged, so
> it changes only when that PR merges.

This page tracks where the code stands against every numbered rule in the protocol specification,
[`papers/protocol.md`](../papers/protocol.md). That copy is the specification as merged, from before route coins; the
current design is `protocol/spec/` in unbrowse-papers (PR 105), and this page has not been redone against it. This
page says what unbrowse-core `main` does
about each rule. Where the two disagree, the page records what the code does, and the spec is left unchanged. The
concept pages ([`concepts/`](concepts/papers.md)) explain the ideas, and each one ends with what is in the code today.

| Part | Covers |
|---|---|
| [Part 1](spec-status/part-1.md) | §0 to §5: conventions, roles and keys, routes and listing, calling and paying, fees and the split, reports and ranking |
| [Part 2](spec-status/part-2.md) | §6 to §11: the bond and capacity, serving, bounties, supply and allocation, what no version may change, launch. Also Annex A (parameters) and Annex C (open items) |

## Counts

322 rules were first checked against `main` at `e8f59f82` on 31 October 2026, and the rows were re-checked against
`main` at `f30d4264` on 3 November 2026. A status of "built" names a code path the auditor read, not a doc that says
so. The counts below are counted from the rows of the two parts.

| | built | partly | differs | not built | n/a | unknown |
|---|---|---|---|---|---|---|
| §0–§5 (163 rules) | 70 | 40 | 11 | 21 | 21 | 0 |
| §6–§11 (163 rules) | 73 | 11 | 1 | 10 | 66 | 2 |
| **All 326** | **143** | **51** | **12** | **31** | **87** | **2** |

Counting epochs in blocks (issue #199) moved R0.7, R1.20 and R1.28 from differs to built.

Roadmap item 8 (branch `domain-proof`, 1 November 2026) moved five rows: R4.14 to built, R4.15 from n/a to built,
and R3.32, R4.11 and R4.17 to partly (the chain stores a site's policy). Its follow-up, the node honouring that policy
(`sitepolicy.rs`), moved R3.32 and R4.17 on to built; R4.11 stays partly (no execute line pays the price). On
11 November 2026 the owner removed R4.15, the domain proof by HTTP witnesses: its row is **removed** and counted as
n/a, the `domain.*` witness parameters of Annex A are kept as **retired**, and a domain is proven by DNSSEC only
(R4.14). A domain without DNSSEC can't be proven; its site share waits in escrow.

Bounties (branch `feat/bounty-bounties`, 2 November 2026) rewrote §8 against the papers' bounty-stake chapter (papers
PR lekt9/unbrowse-papers#46, merged; staging 6ab23ea), whose chapter has 30 rules where staging's had 25: 15 built,
15 retired. The adopted parameters are constants (builder share 50%, respond window 30 epochs, on); R8.5 pays the next
builder 50% of what remains.

Spec §84 (3 November 2026; core PR #205, 4 November 2026) moved the bounties onto its rules. The release is the
poster's named call: a receipt line's `bounty` field names one stake and one report (R3.14), and Settlement's claim of
that line releases the stake (R8.26). Reports are filed per stake, with single and batch declines (R8.4, R8.28, R8.31).
A line counts only at `max(fee, 1 unit)` (R4.33). The owner decided R8.11 on 4 November 2026: every deployment ships the
bounties (`DeployLean`, `chain deploy`, the devnet).

The node's bounty steps (spec §88, papers PR lekt9/unbrowse-papers#70, 4 November 2026) added R8.32 to R8.35, all
client rules and all built (`autobounty.rs`): the node reports, releases and declines for its owner as its agent judges,
off by default since the external security review round 3, 2026-11-04 (R8.35 departs: `bounty auto on` starts it), and a release or decline waits on the owner's yes. Since §84 a release is the node naming the owner's next paid call to the
reported entry once the agent says yes; the node then claims that line itself.

The re-check of 3 November moved rows the code had caught up with: the free-failure cap (`FailureCap.sol`: R4.20 to
R4.25, R4.29, R10.4, R7.5, R7.6), listings learned at first claim with credit to the earliest root (`Listings.sol`:
R1.3, R2.4, R2.15, R2.16, R2.18, R3.13, R3.22), fraud proofs (R2.11, R6.6), a node's own routes free to its own agents
(R3.12, R3.34), and contracts with no admin (R1.10, R10.3). Rules the papers retired in spec §78 (no ratings), §79 (no
relayer, no pay on fetch) and §80 (no reserve builders part) are n/a. Against the papers' staging at faa967d it added
the rules the pages lacked (R2.14a, R6.36, R7.29, all built), and moved R5.3, R9.2 and R9.28 to built. Main's own
changes of 3 November are kept: R1.22 (#155) and R1.25 (#160) built, R3.4's text (#156).

Spec §92 item D9 (core, 5 November 2026) closed a dodge in R6.9 without changing a status: a claim whose withholding
swap failed, for example because a batch of claims was too big for the pool's 1% impact limit, used to be paid in full.
Now the withheld half waits in Settlement as USDC for the claim's routes, is swapped and staked by the wallet's
`stakeHeld` at most 0.5% of the pool a swap, and is forfeited by a fraud proof. It is never paid out. The 50% share is
unchanged.

The 2026-11-02 contract audit's fixes (4 Highs, 11 Mediums) changed no status but tightened rules: R8.26 (only the
poster's explicit verify of one report releases), R8.5 (a failed builder is never repaid on that stake), R8.28 (decline
cursor, one live report per builder, withdrawal held only by reports from before it), the line rules behind R6.27 and
R8.26 (a line for less than the entry's fee checks, spends and counts nothing, S-1), R6.30 (delegation splits first; delegation itself was retired by spec §89 on 4 November 2026),
R6.16 (commitments bind the evidence; since issue #184, no granted key is evidence at all), R2.18 (credit final after 7 epochs) and
R4.14 (an HTTP binding's inception was its bind time; moot since R4.15's removal). R8.26, R8.5, R8.28 and the S-1 floor are also being written into
the papers by a separate run; R2.18's finality is a spec change still to be written.

Statuses:
- **n/a** covers launch, governance, disclosures, open questions, off-chain process and rules the spec has removed.
- **unknown** marks the two rules whose answer lies outside this repo (R9.1, R10.2: the mainnet UNB's source).

§0's informative note on versioned files and protocols adds no rule, so it isn't counted; it is built (roadmap item 9,
[part 1 §0](spec-status/part-1.md#0-conventions)).

Annex A was re-checked on 3 November against the papers' `protocol/params.toml` at staging faa967d. Of its 132
parameters, 84 match the code, 10 match in part, 1 has another value in the code (`liveness.detection_lag`), 19 have
nothing in the code yet, 16 are launch or owner decisions or left open, and 2 are unknown. It also keeps, marked
retired, the 12 keys the papers removed (`relay.margin`, now `fees.batch_margin`; `fees.fetch_authorisation`; the
refund right's `min_sites` and `min_epochs`; `partner.*`; `pool.fee_later*`; `agent.confirm_*`;
`launch.gate_payers`; `bond.share_multiple`).
