---
sut_path: /private/tmp/claude-501/-Users-lewistham-unbrowse/5b85a6cb-e9d4-4f8a-9232-a6da19ecd1b4/scratchpad/harness
commit: e96f00c1e97085c40dd1455335a4d75bd7fb5c09
updated: 2026-10-30
---

# every-listed-entry-is-served-even-when-its-body-is-shared

**Found by the harness's local run on the deck, not by the research pass.**

## Property

Every live entry a node lists is one it serves: a caller paying for that entry's body gets it, whatever other entry
the node also lists.

## What the deck showed (e96f00c1)

The first fixture had two routes that make the same call, `POST /api/cart?q=` with the caller's session: one listed
as "Add an item to the cart", one as "Look up items". Their bodies are byte-identical, so their content ids are equal.
A caller fetching the second entry failed every time: activity "No node served the body of entry df92d7bbb2…", note
"a provider refused: the voucher pays for another entry". The line was a failed use, and the entry went toward dark.

## Mechanism (code reading)

`share::held` (`unbrowse-node/app/src/share.rs`) finds the entry a content id is served under with the first listing
in the book whose `content_id` matches, so a body two entries share is only ever served as the first one. `release`
then checks the voucher against that entry (`network.rs`: "the voucher pays for another entry") and refuses the
other entry's caller.

## Antithesis angle

A fixture with two entries sharing one body, and `Always(served)` on a paid fetch of either from the contributor
while it is up. The harness's fixture now gives the read-worded write route its own call (`POST /api/lookup`), so this
case isn't driven by default.

## Open questions

- Should a body served under several entries be looked up by (content id, entry) from the voucher, or should
  listing a second entry with an existing body be refused?
