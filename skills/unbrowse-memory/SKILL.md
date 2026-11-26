---
name: unbrowse-memory
description: Remember and recall what an Unbrowse route returned, find a previously seen web view across local agent sessions, and compare a fresh authorized read with what the user saw earlier. Use when someone wants to remember a web result, asks what changed since a prior look, or asks a question that needs related records from the same API, such as which open orders contain recalled products.
---

# Unbrowse memory

Use the connected `unbrowse_do` tool for a site's answer. Use [scripts/memory.py](scripts/memory.py) for local checkpoint storage and retrieval. The helper uses Python 3 with SQLite FTS5. Paths in the examples are relative to this skill folder.

Choose a scope alias with the owner once per account or workspace and reuse it across sessions. The scope selects a local database under `~/.unbrowse/memory-skill` (`UNBROWSE_MEMORY_HOME` overrides it). Agents running as this OS user can read those files. Use the matching account for a fresh site read.

## Remember a result

When asked to remember a result, take the successful, checked `unbrowse_do` JSON object and pass it verbatim as `reply` in a JSON request to:

```sh
python3 -I scripts/memory.py --scope work remember
```

Send the request on stdin. If using a file, protect it with owner-only permissions and discard it after import. Keep only fields the user wants remembered. Use nonsecret labels, goals and source parameters. Use names from the route for the inputs to your read. Put credentials in the node's own authentication flow. Ask the original route for the selected response fields when necessary.

If a route marks an input secret, the helper only accepts a root source URL. A stored URL path could carry the input's value. When a keyed record is missing a selected detail, the checkpoint retains the key and marks coverage partial.

For a shared route (`how: network`), call `unbrowse_inspect` with the reply's `entry.id` as `route_id` and include its JSON as `inspection`. This reads the body held on your node and checks which entry and content produced the answer. If that body is unavailable, report that the result couldn't be saved with a route reference.

If a browser answer's `result.answer_route_id` differs from `route.id`, keep the live answer in the conversation and obtain a checked route read before saving a checkpoint.

```json
{
  "view": "release-blockers",
  "label": "Release blockers",
  "expected": null,
  "source": {
    "url": "https://example.com/issues?state=open",
    "goal": "Read open release blockers",
    "inputs": {},
    "fields": ["items[].id", "items[].title", "items[].state"]
  },
  "rows": "/items",
  "key": "/id",
  "fields": ["/title", "/state"],
  "reply": {
    "how": "called",
    "route": {"id": "route-from-node", "site": "example.com", "write": false},
    "result": {"ok": true, "data": {"items": [{"id": 42, "title": "Fix sign-in", "state": "open"}]}}
  }
}
```

For a single record, use `"rows": ""` for the root or point to a nested object, and omit `key`. Keep the actual URL, goal, explicit inputs and fields sent. Select fields with JSON Pointers relative to each record. Writes, failed replies, truncated results and ignored inputs are rejected.

## Recall and compare

1. Run `python3 -I scripts/memory.py --scope work recall "release blockers"`. Use an exact view name when you have it. Open a result with `get <observation_id>` in the same scope. Its `binding` holds the route ID and the original arguments.
2. For a current comparison, recall the head **before** calling `unbrowse_do` again under the owner's normal authorization. Submit the new reply with that head's `observation_id` as `expected` and its `checked_at` as `expected_checked_at`. If it advanced, get a fresh reply. A changed route binding or response origin needs a new view. Use `compare <before-id> <after-id>` to compare any two retained checkpoints for the same view. A record absent from a response might still exist on the site.
3. Cite the checkpoint IDs, recording times and source when explaining a difference. If the fresh read fails, report it and cite the last recorded observation. `checked_at` records local confirmation time. A repeated result with identical values and response pointers advances that time and keeps the original observation ID. A reordering keeps a new observation so both sets of pointers can be cited.
4. Use `forget <view> <current-id>` when the owner asks to remove that view, its history, and its relationship rules from the store.

For an ambiguous query, local MiniLM can add one dense candidate alongside lexical results. With FastEmbed and the MiniLM model already cached locally, run `recall "…" --semantic 0.45` in that Python environment. The score is a retrieval cutoff. The agent judges which returned evidence answers the question. Explicit route reads still go through Unbrowse.

## Answer questions about related records

For “Which of my open orders contain recalled products?”, work out which reads show open orders, product IDs and recall status. Use a relevant saved relationship if available. Otherwise, use the API's documentation or explicit response references to establish the relationship. Resolve the view names, field selectors and helper arguments internally. If an essential detail is ambiguous, ask about that detail in the user's terms. If the relationship can't be verified, describe which records you found and where the evidence runs out.

For a one-off answer, keep both reads in the same authorized account. A relationship requires matching HTTPS `result.answer_origin` from both reads. This is the origin that served the response after redirects, including the port. The URLs supplied to `unbrowse_do` can be pages that use the API. Use a private temporary directory as `UNBROWSE_MEMORY_HOME` with a scope you choose, such as `session`, then clean it up. For an explicitly remembered view, use the matching saved account scope. Summarize the result with source links and any gaps.

Remember the source first. Its selected fields must include the reference, such as `/product_id`. A target such as `products` can use its record key `/id` or a selected scalar field. Register the relationship by passing JSON on stdin to `python3 -I scripts/memory.py --scope work link`:

```json
{
  "name": "order-product",
  "from": {"view": "orders", "field": "/product_id"},
  "to": {
    "view": "products",
    "field": "/id",
    "source": {
      "url": "https://api.example.com/products",
      "goal": "Read product IDs and recall status",
      "inputs": {},
      "fields": ["items[].id", "items[].recalled"]
    }
  }
}
```

When the target read has query parameters or explicit inputs, remember its checked reply before registering the relationship. The target's route metadata is needed to check those arguments before saving them.

Run `links` to find existing rules and `graph order-product` to follow one rule. Use `--key` with a JSON integer or quoted string to select one source record. For a historical answer, include both `--source <observation_id>` and `--target <observation_id>`. Cite the observation ID, timestamp and response pointer on each side. Pointers locate values in the original `unbrowse_do` result's `data` as received by the skill. `get` can inspect the retained fields at those pointers.

Read `linked` rows as observed matches. Missing, incompatible, or ambiguous results leave the relationship unresolved. When the user's question calls for a current answer, pass `next_read.args` to the normal Unbrowse tool if that read is needed and authorized. Remember the result with the exact declared target arguments, and query the graph again. For a question about what was previously seen, use its recorded evidence. A checkpoint without an observed API origin or response pointers needs a fresh route read before it can support a join. Treat dates and coverage as part of the answer, including partial results caused by pagination, browser-returned collections, or limits.
