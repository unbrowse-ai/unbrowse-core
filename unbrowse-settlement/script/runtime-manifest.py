#!/usr/bin/env python3
"""Writes ../unbrowse-node/app/contracts/runtime.json from forge's `out/`, or checks it (`--check`).

The node refuses a live network whose contracts aren't built from these sources (`chain/conform.rs`). It can't compare
bytes straight off: a deployment's immutables differ, and the compiler's metadata at the end of the code changes with a
comment. So for each contract a deployment is made of, this records the code's size, what to blank, and the SHA-256 of
what is left. Some of those contracts are made by another's constructor and have no artifact in `app/contracts/`, so the
record is made from the build: run it after copying the artifacts (README section 10). CI runs `--check`.
"""
import hashlib
import json
import os
import pathlib
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent.parent
MANIFEST = HERE.parent / "unbrowse-node/app/contracts/runtime.json"

# Every contract a shared deployment is made of: the node's name for it, then forge's source file and contract name.
CONTRACTS = {
    "LeanSettlement": ("LeanSettlement.sol", "LeanSettlement"),
    "Listings": ("Listings.sol", "Listings"),
    "FailureCap": ("FailureCap.sol", "FailureCap"),
    "RouteStakes": ("RouteStakes.sol", "RouteStakes"),
    "Checks": ("Checks.sol", "Checks"),
    "Domains": ("Domains.sol", "Domains"),
    "FixedDNSSEC": ("FixedDNSSEC.sol", "FixedDNSSEC"),
    "Bounties": ("Bounties.sol", "Bounties"),
    "Breaks": ("Breaks.sol", "Breaks"),
    # Not reached from Settlement: the network's file names it, and the node holds it to Settlement (`conform.rs`).
    "RoutePositions": ("RoutePositions.sol", "RoutePositions"),
    "PositionWallet": ("RoutePositions.sol", "PositionWallet"),
    "UnbPool": ("Pool.sol", "UnbPool"),
    "V4UnbPool": ("V4UnbPool.sol", "V4UnbPool"),
}

ABOUT = (
    "What each contract's deployed code must be, with its immutables and the compiler's metadata blanked. "
    "Written by unbrowse-settlement/script/runtime-manifest.py; read by chain/conform.rs."
)


def blanks(deployed: dict) -> tuple[bytes, list[tuple[int, int]]]:
    """The (start, length) stretches of the code a deployment or a comment may change."""
    code = bytes.fromhex(deployed["object"].removeprefix("0x"))
    spans = {(r["start"], r["length"]) for refs in (deployed.get("immutableReferences") or {}).values() for r in refs}
    # Solidity ends the code with its CBOR metadata and that metadata's length, in two bytes.
    tail = int.from_bytes(code[-2:], "big") + 2
    if tail > len(code):
        raise SystemExit("code that ends in no metadata")
    spans.add((len(code) - tail, tail))
    return code, sorted(spans)


def record(source: str, name: str) -> dict[str, object]:
    path = HERE / "out" / source / f"{name}.json"
    code, spans = blanks(json.loads(path.read_text())["deployedBytecode"])
    masked = bytearray(code)
    for start, length in spans:
        masked[start : start + length] = bytes(length)
    return {"size": len(code), "sha256": hashlib.sha256(masked).hexdigest(), "blank": [list(s) for s in spans]}


def main() -> None:
    made = {"about": ABOUT, "contracts": {n: record(*c) for n, c in CONTRACTS.items()}}
    text = json.dumps(made, indent=1) + "\n"
    if "--check" not in sys.argv:
        # Written whole or not at all: a half-written manifest would make the node refuse every network.
        with tempfile.NamedTemporaryFile("w", dir=MANIFEST.parent, delete=False) as f:
            f.write(text)
        os.replace(f.name, MANIFEST)
        return
    kept = json.loads(MANIFEST.read_text())["contracts"]
    stale = sorted(n for n, r in made["contracts"].items() if kept.get(n) != r)
    if stale:
        raise SystemExit(f"runtime.json doesn't match the sources for: {', '.join(stale)}. Run script/runtime-manifest.py")


if __name__ == "__main__":
    main()
