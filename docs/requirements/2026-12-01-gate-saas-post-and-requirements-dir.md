# 2026-12-01 — SaaS POST actions (with registration & login) in bench gates + conflict-free requirements dir

- **Date**: 2026-12-01
- **Lewis's words**: "our bench gates are supposed to show not only get but post type actions on saases too, include registration and login" + eliminate `docs/REQUIREMENTS.md` merge conflicts across concurrent PRs.
- **Behaviour**:
  1. `test-banks/gate/slice.json` and `bank.json` cover all four phases (`cold`, `warm`, `authed`, `post`), including SaaS registration, login, and POST write actions (`phases:expandtesting-notes#post`, `phases:parabank#post`) driven by `test-banks/gate/prompt-post.md`.
  2. `.github/scripts/promotion_gate.py` reports a per-action-type breakdown (`action types: get N/M, auth N/M, post N/M`) in its task bank summary without altering the existing `right N, ...` line.
  3. Per-PR requirement entries live under `docs/requirements/` (excluded from the public mirror via `.github/public-tree-exclude`).
- **Test / Contract**: `.contracts/regressions/gate-saas-post-and-requirements-dir.json`, `.github/scripts/test/test_gate_saas_post.py`, `test-banks/gate/test_slice_manifest.py`.
