# Coverage exclusions

Code left out of the line-coverage count that gates a promotion of staging to public (UNB-208, AGENTS.md "Tests,
requirements and the merge scorecard"). The count covers the Rust workspaces (`unbrowse-node`,
`unbrowse-browser/core`, `unbrowse-browser/cli`) and both SDKs (`unbrowse-sdk/typescript`, `unbrowse-sdk/python`).

Only a row in the table below is excluded, and only once Lewis has approved it: the approval column names when and
where. Nothing else is left out, and nothing is left out to reach the number. A file that is only built on another
system, or written by a generator, is the kind of thing that belongs here; code that is hard to test is not.

`.github/scripts/promotion_gate.py coverage` reads this table. Each path is a glob over repository paths
(`fnmatch`: `*` crosses `/`). A row whose approval cell is empty is refused, not applied.

## Approved

| Path (glob) | Why | Approved by Lewis (date, where) |
|---|---|---|
