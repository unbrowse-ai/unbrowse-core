#!/usr/bin/env python3
"""L1 source witness for chrome-cap: verifies all four general Chrome-proliferation guards exist in source."""
from __future__ import annotations

import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]


class ChromeCapSourceTest(unittest.TestCase):
    def test_session_has_global_concurrent_mint_cap(self) -> None:
        text = (ROOT / "unbrowse-node/crates/browser/src/session.rs").read_text(encoding="utf-8")
        self.assertIn("MAX_CONCURRENT_MINTS", text)
        self.assertIn("UNBROWSE_MAX_BROWSERS", text)
        self.assertIn("acquire_mint_slot", text)

    def test_browse_has_lru_open_site_browser_cap(self) -> None:
        text = (ROOT / "unbrowse-node/app/src/browse.rs").read_text(encoding="utf-8")
        self.assertIn("MAX_OPEN_SITES", text)
        self.assertIn("fn sites_to_evict(", text)
        self.assertIn("evict_lru_sites(", text)

    def test_mint_blocks_emfile_and_timeout_program_fallback_and_cleans_session_file(self) -> None:
        text = (ROOT / "unbrowse-node/crates/learn/src/mint.rs").read_text(encoding="utf-8")
        self.assertIn("fn should_fallback_to_program(", text)
        self.assertIn("Too many open files", text)
        self.assertIn("forget_program_session(", text)

    def test_main_raises_unix_nofile_limit_at_startup(self) -> None:
        text = (ROOT / "unbrowse-node/app/src/main.rs").read_text(encoding="utf-8")
        self.assertIn("fn raise_nofile_limit(", text)
        self.assertIn("RLIMIT_NOFILE", text)


if __name__ == "__main__":
    unittest.main()
