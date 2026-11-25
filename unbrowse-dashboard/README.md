# unbrowse-dashboard

How Unbrowse does on its tests over time, run by run (UNB-250). A TanStack Start page on a Cloudflare Worker with D1.

Staging: https://unbrowse-dashboard-staging.$CF_WORKERS_SUBDOMAIN.workers.dev (`?branch=main`, `?branch=all`).

## Where the numbers come from

| Chart | Workflow | Artifact read by `collect/parse.mjs` |
|---|---|---|
| Benchmark slice, Full benchmark | Gate bank | `gate-bank-slice-*` / `gate-bank-full-*`: `verdict.md`, `results.jsonl` (cost) |
| Top 1,000 sites | Gate 1k on a release branch, or Gate bank (scope `top1k`) by hand | `gate-1k-*`: `verdict.md` (the release gate's counts), `results.jsonl` (cost) |
| Agent QA | QA | `qa-report`: `qa-verdict.json`, `qa-cost.json` |
| Line coverage | Coverage | `coverage-summary-*/coverage-summary.json` (`rust_all`) |
| Minutes per run | all four, with CI | the run's start and end |

QA and Gate bank call `.github/workflows/dashboard-post.yml` from their last job (Gate bank's waits for its top1k job, so
`gate-1k-<tree>` is there to read; a run that gate-1k.yml calls on a release branch posts as `Gate 1k`, shown under that
branch or `?branch=all`); CI and Coverage take pull requests or change often, so `.github/workflows/dashboard.yml` posts them on `workflow_run`, one post per run that ended (a post
is one run's record), and the nightly `Fresh seeds` run with them (its conclusion and minutes). Pull request runs are
never posted. The live-site bank (Bank: the 30 hard sites and Lundy's reads) was removed on 25 Nov 2026 (UNB-307, Lewis:
"remove the bank"); its old rows stay in D1 and no chart reads them.
The repository secret `DASHBOARD_INGEST_KEY` signs each post (HMAC-SHA256 over `<unix time>.<body>`, `src/lib/sign.mjs`).

## Commands

    bun install --frozen-lockfile
    node --test test/*.test.mjs                       # parsers, signing, the doors on SQLite
    npx tsc --noEmit && npx vite build
    node gate.mjs <url>                               # deployed: DASHBOARD_GATE_OK
    node collect/collect.mjs run <run-id> --dry       # one run's record, not posted
    node collect/collect.mjs backfill --since 2026-11-13 --post <url>   # DASHBOARD_BACKFILL_OK

Deploys ride the release train: `node .deploy/deploy.mjs staging` from the repo root (builds, migrates D1, deploys,
gates). `wrangler.vite.jsonc` is what the build reads; `wrangler.staging.jsonc` / `wrangler.jsonc` deploy its output.
