# Requirements ledger

A behaviour Lewis asks for is one row here and a test that fails when it is gone (AGENTS.md, "Tests, requirements and
the merge scorecard"). A row he later replaces is marked SUPERSEDED, never deleted.

| Date | Lewis's words | Source | Behaviour | Test that holds it |
|---|---|---|---|---|
| 2026-11-18 | "stop using ci as a usage test. we need to actually run the application end to end before you make any pr." | chat, after #645 | No pull request before the change has run on your machine; CI never the first run. **SUPERSEDED 2026-11-19** by the row below. | none (superseded) |
| 2026-11-19 | "find proper agent mcp skill testing best practices and full it" (decided "full") | UNB-235 | Agent QA (qa.yml) runs on every push to staging and main on the pushed commit, plus nightly and by hand; never on a pull request or a fork's code; a newer push cancels the older run. A model-free MCP check pictures every step and fails on any failed step. The agent guide says push, then watch the run and fix it in the same session. | `.github/scripts/test/test_workflow_security.py` (`test_model_secrets_are_unavailable_to_pull_request_controlled_workflow_code`), `.github/scripts/test/test_agent_guide.py`, `.github/qa/test_mcp_check.py` |
