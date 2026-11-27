"""The node's tests that need Anvil, by their full names, for coverage.yml's node job (UNB-208).

They are `#[ignore = "needs Anvil"]` because a plain `cargo test` has no chain; the node coverage job installs Anvil
and runs exactly these with `-- --ignored --exact`. The other ignored tests (a live site, a real browser walk, DNS)
stay out.

Reads the ignored tests' list (`cargo test ... -- --ignored --list` output) on stdin, scans the sources under the given
roots for the functions marked `needs Anvil`, and prints the listed tests whose last name is one of them, one a line.
"""
import os
import re
import sys

MARK = re.compile(r'#\[ignore\s*=\s*"needs Anvil"\]')
FN = re.compile(r"\bfn\s+([A-Za-z0-9_]+)")


def anvil_fns(roots):
    """Names of the functions marked `needs Anvil` (the first `fn` after the mark)."""
    names = set()
    for root in roots:
        for d, _, files in os.walk(root):
            for f in files:
                if not f.endswith(".rs"):
                    continue
                with open(os.path.join(d, f), encoding="utf-8") as fh:
                    text = fh.read()
                for m in MARK.finditer(text):
                    fn = FN.search(text, m.end())
                    if fn:
                        names.add(fn.group(1))
    return names


def selected(listing, names):
    """The full test names in a libtest `--list` output whose last segment is in `names`, in order, once each."""
    out = []
    for line in listing.splitlines():
        if not line.endswith(": test"):
            continue
        full = line[: -len(": test")]
        if full.rsplit("::", 1)[-1] in names and full not in out:
            out.append(full)
    return out


if __name__ == "__main__":
    roots = sys.argv[1:] or ["app/src"]
    for t in selected(sys.stdin.read(), anvil_fns(roots)):
        print(t)
