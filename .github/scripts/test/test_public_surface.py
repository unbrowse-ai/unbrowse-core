"""The public repository (unbrowse-ai/unbrowse) gets this tree, minus .github/public-tree-exclude, so nothing in it may
name a client, a person's home folder or the owner's Cloudflare account (23 Nov 2026: public main carried a client's
worker name in .deploy/soak.mjs, a client repo in AGENTS.md, /Users/<owner> and the account's workers.dev subdomain).

Runner labels (the Deck pool's and the Mac's) are not listed: workflows select runners by them, and renaming them means
registering the runners again."""
import pathlib
import re
import subprocess
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[3]

# Each is something that must not reach the public tree, and why.
FORBIDDEN = {
    r"client-a": "a client's name",
    r"hoy ?san": "a client's name",
    r"/Users/lewis": "a person's home folder",
    r"/home/owner": "a person's home folder",
    r"lewis-6d8": "the owner's Cloudflare account subdomain",
    r"garan2314": "a person's private email",
}
# This file names them in order to forbid them.
ALLOWED = {".github/scripts/test/test_public_surface.py"}


def excluded():
    lines = (ROOT / ".github/public-tree-exclude").read_text().splitlines()
    return [l.strip() for l in lines if l.strip() and not l.startswith("#")]


def public_files():
    out = subprocess.run(["git", "ls-files", "-z"], cwd=ROOT, capture_output=True, check=True).stdout
    skip = excluded()
    for name in out.decode().split("\0"):
        if name and name not in ALLOWED and not any(name == s or name.startswith(s) for s in skip):
            yield name


class PublicSurface(unittest.TestCase):
    def test_the_public_tree_names_no_client_home_folder_or_account(self):
        pattern = re.compile("|".join(f"({p})" for p in FORBIDDEN), re.IGNORECASE)
        found = []
        for name in public_files():
            path = ROOT / name
            try:
                text = path.read_text(errors="ignore")
            except (IsADirectoryError, FileNotFoundError):
                continue
            for n, line in enumerate(text.splitlines(), 1):
                m = pattern.search(line)
                if m:
                    why = next(w for p, w in FORBIDDEN.items() if re.search(p, m.group(0), re.IGNORECASE))
                    found.append(f"{name}:{n}: {why} ({m.group(0)})")
        self.assertEqual(found, [], "\n" + "\n".join(found))


if __name__ == "__main__":
    unittest.main()
