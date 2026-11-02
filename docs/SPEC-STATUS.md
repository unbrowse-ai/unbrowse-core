# Spec status

This page tracks where the code stands against every numbered rule in the protocol specification,
[`papers/protocol.md`](../papers/protocol.md). The papers are the design. This page says what unbrowse-core `main` does
about each rule. Where the two disagree, the page records what the code does, and the spec is left unchanged. The
concept pages ([`concepts/`](concepts/papers.md)) explain the ideas, and each one ends with what is in the code today.

| Part | Covers |
|---|---|
| [Part 1](spec-status/part-1.md) | §0 to §5: conventions, roles and keys, routes and listing, calling and paying, fees and the split, reports and ranking |
| [Part 2](spec-status/part-2.md) | §6 to §11: the bond and capacity, serving, bounties, supply and allocation, what no version may change, launch. Also Annex A (parameters) and Annex C (open items) |

## Counts

301 rules were checked against `main` at `e8f59f82`, on 31 October 2026. A status of "built" names a code path the
auditor read, not a doc that says so.

| | built | partly | differs | not built | n/a | unknown |
|---|---|---|---|---|---|---|
| §0–§5 (161 rules) | 45 | 44 | 22 | 36 | 14 | 0 |
| §6–§11 (145 rules) | 43 | 19 | 9 | 20 | 51 | 3 |
| **All 306** | **88** | **63** | **31** | **56** | **65** | **3** |

Roadmap item 8 (branch `domain-proof`, 1 November 2026) moved five rows: R4.14 to built, R4.15 from n/a to built,
and R3.32, R4.11 and R4.17 to partly (the chain stores a site's policy). Its follow-up, the node honouring that policy
(`sitepolicy.rs`), moved R3.32 and R4.17 on to built; R4.11 stays partly (no execute line pays the price).

Dibs bounties (branch `feat/dibs-bounties`, 2 November 2026) rewrote §8 against the papers' dibs-stake chapter (papers
PR lekt9/unbrowse-papers#46, merged; staging 6ab23ea), whose chapter has 30 rules where staging's had 25: 15 built,
15 retired. The adopted parameters are constants (builder share 50%, respond window 30 epochs, on); R8.5 pays the next
builder 50% of what remains. No deployment ships them by default (R8.11 OPEN).

The 2026-11-02 contract audit's fixes (4 Highs, 11 Mediums) changed no status but tightened rules: R8.26 (only the
poster's explicit verify of one report releases), R8.5 (a failed builder is never repaid on that stake), R8.28 (decline
cursor, one live report per builder, withdrawal held only by reports from before it), the line rules behind R6.27 and
R8.26 (a line for less than the entry's fee checks, spends and counts nothing, S-1), R6.30 (delegation splits first),
R6.16 (commitments bind the evidence; granted keys judged at the commitment), R2.18 (credit final after 7 epochs) and
R4.14 (an HTTP binding's inception is its bind time). R8.26, R8.5, R8.28 and the S-1 floor are also being written into
the papers by a separate run; R2.18's finality is a spec change still to be written.

Statuses:
- **n/a** covers launch, governance, disclosures, open questions, off-chain process and rules the spec has removed.
- **unknown** marks the three rules whose answer lies outside this repo.

§0's informative note on versioned files and protocols adds no rule, so it isn't counted; it is built (roadmap item 9,
[part 1 §0](spec-status/part-1.md#0-conventions)).

Annex A has 123 parameters. 44 match the code, 7 match in part, 5 have another value in the code, 47 have nothing in
the code yet, 18 are launch or owner decisions, and 2 are unknown. Roadmap item 8 added the twelve `domain.*`
parameters and set `escrow.wait`, all of them built in `Domains.sol`, and built `routes.site_hosts_max`.

## Being fixed

Two findings are being fixed on branch `fetched-route-safety`. Their rows will change when it merges.

- **R2.28.** A route fetched from another node can reach private addresses and run over plain HTTP. The fix holds every
  request of a route this node didn't learn to public addresses and HTTPS, checked at connect time.
- **R3.12 and R3.34.** A node's own agents pay the node's own fee once its route is listed. The fix makes a node's own
  routes free to its own agents.
