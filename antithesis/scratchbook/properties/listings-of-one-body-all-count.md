# Listings of one body all count

**Status:** open; found 2026-11-03, a node defect against the spec.

**Spec:** R2.16: listings only accumulate, and nothing is overwritten. R2.21: an identical copy is the same entry, and
only its first publisher sets its price. R2.22: descriptions are what clients find candidates by. R2.4: an entry is
named by its body's content id.

**Property:** when two live listings name one body, a client keeps both. A goal worded like either one finds the
entry, and the terms of the first publisher's listing are never replaced by a later one.

**Assertion:** `parallel_driver_call.py`, Sometimes: "a write goal finds its route by its own listing's words though
another listing shares the body (R2.16, R2.21)".

**Evidence (local, 2026-11-03, core main d35db2f):**

- node-1 publishes both listings: route-cart, "Add an item to the cart", and route-lookup, "Look up items". They
  have the same content id, `sha256:8b9be256…`, so one entry, `0xe5aab3…`.
- node-3's `known-listings-*.json` holds only the "Look up items" listing.
- With no owner driver running, `/v1/do` for "add an item to the cart" was refused 6 times out of 6:
  `422 browser_missing`. The node never asked the network for the write route. "search items" succeeded 6 times out
  of 6.

**Cause:** `Share::saw` (`unbrowse-node/app/src/share.rs`) keeps one listing per entry, the one with the newest
version. On an equal version the later one wins (`<=`). The listing seen second replaces the first, whatever its
route, description or contributor. `known_on` then shows only that one, and `network_goal` matches goal words against
it alone.

**Risk (inferred, not tested):** a copier who lists someone else's body at the same or a higher version replaces the
original listing's terms in every client that reads the copy later.

**Fix direction:** key the known listings by listing (entry, contributor, route id), not by entry, and match goals
against every live listing of an entry. Credit and price stay with the first publisher (R2.18, R2.21).
