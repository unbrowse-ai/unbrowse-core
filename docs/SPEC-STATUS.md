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
| §0–§5 (161 rules) | 41 | 43 | 23 | 39 | 15 | 0 |
| §6–§11 (140 rules) | 28 | 19 | 9 | 41 | 40 | 3 |
| **All 301** | **69** | **62** | **32** | **80** | **55** | **3** |

Statuses:
- **n/a** covers launch, governance, disclosures, open questions, off-chain process and rules the spec has removed.
- **unknown** marks the three rules whose answer lies outside this repo.

§0's informative note on versioned files and protocols adds no rule, so it isn't counted; it is built (roadmap item 9,
[part 1 §0](spec-status/part-1.md#0-conventions)).

Annex A has 123 parameters. 43 match the code, 8 match in part, 5 have another value in the code, 47 have nothing in
the code yet, 18 are launch or owner decisions, and 2 are unknown.

## Being fixed

Two findings are being fixed on branch `fetched-route-safety`. Their rows will change when it merges.

- **R2.28.** A route fetched from another node can reach private addresses and run over plain HTTP. The fix holds every
  request of a route this node didn't learn to public addresses and HTTPS, checked at connect time.
- **R3.12 and R3.34.** A node's own agents pay the node's own fee once its route is listed. The fix makes a node's own
  routes free to its own agents.
