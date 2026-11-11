#!/usr/bin/env python3
"""Writes ../unbrowse-node/app/contracts/runtime.json from forge's `out/`, or checks it (`--check`).

The node refuses a live network whose contracts aren't built from these sources (`chain/conform.rs`). It can't compare
bytes straight off: a deployment's immutables differ, and the compiler's metadata at the end of the code changes with a
comment. So for each contract a deployment is made of, this records the code's size, what to blank, and the SHA-256 of
what is left. Some of those contracts are made by another's constructor and have no artifact in `app/contracts/`, so the
record is made from the build: run it after copying the artifacts (README "Building and testing"), after
`FOUNDRY_PROFILE=v4 forge build` and then `forge build`, or pass `--build` to run both first. CI runs `--check`.
"""
import hashlib
import json
import os
import pathlib
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent.parent
MANIFEST = HERE.parent / "unbrowse-node/app/contracts/runtime.json"

# Every contract a shared deployment is made of: the node's name for it, then forge's source file and contract name.
# Listings and FailureCap are made by Settlement's constructor, FixedDNSSEC by Domains', RouteCoin (the implementation
# every coin is a clone of) by RouteCoins', and CoinInitGuardHook by CoinGraduation's. ListingTerms is an internal
# library, compiled into Listings, with no address of its own.
CONTRACTS = {
    "LeanSettlement": ("LeanSettlement.sol", "LeanSettlement"),
    "Listings": ("Listings.sol", "Listings"),
    "FailureCap": ("FailureCap.sol", "FailureCap"),
    "Domains": ("Domains.sol", "Domains"),
    "FixedDNSSEC": ("FixedDNSSEC.sol", "FixedDNSSEC"),
    "UnbPool": ("Pool.sol", "UnbPool"),
    "V4UnbPool": ("V4UnbPool.sol", "V4UnbPool"),
    "RouteCoins": ("RouteCoins.sol", "RouteCoins"),
    "RouteCoin": ("RouteCoin.sol", "RouteCoin"),
    "CoinStakes": ("CoinStakes.sol", "CoinStakes"),
    "CoinFetch": ("CoinFetch.sol", "CoinFetch"),
    "CoinBounties": ("CoinBounties.sol", "CoinBounties"),
    "CoinGraduation": ("CoinGraduation.sol", "CoinGraduation"),
    "CoinInitGuardHook": ("CoinInitGuardHook.sol", "CoinInitGuardHook"),
}

ABOUT = (
    "What each contract's deployed code must be, with its immutables and the compiler's metadata blanked. "
    "Written by unbrowse-settlement/script/runtime-manifest.py; read by chain/conform.rs."
)


def blanks(deployed):
    """The (start, length) stretches of the code a deployment or a comment may change."""
    code = bytes.fromhex(deployed["object"].removeprefix("0x"))
    spans = {(r["start"], r["length"]) for refs in (deployed.get("immutableReferences") or {}).values() for r in refs}
    # Solidity ends the code with its CBOR metadata and that metadata's length, in two bytes.
    tail = int.from_bytes(code[-2:], "big") + 2
    if tail > len(code):
        raise SystemExit("code that ends in no metadata")
    spans.add((len(code) - tail, tail))
    return code, sorted(spans)


def record(source, name):
    path = HERE / "out" / source / f"{name}.json"
    code, spans = blanks(json.loads(path.read_text())["deployedBytecode"])
    masked = bytearray(code)
    for start, length in spans:
        masked[start : start + length] = bytes(length)
    return {"size": len(code), "sha256": hashlib.sha256(masked).hexdigest(), "blank": [list(s) for s in spans]}


def main():
    if "--build" in sys.argv:
        subprocess.run(["forge", "build"], cwd=HERE, check=True, env={**os.environ, "FOUNDRY_PROFILE": "v4"})
        subprocess.run(["forge", "build"], cwd=HERE, check=True)
    if not (HERE / "out/v4/PoolManager.sol/PoolManager.json").exists():
        raise SystemExit("run FOUNDRY_PROFILE=v4 forge build first (or pass --build): no out/v4/PoolManager.sol")
    made = {"about": ABOUT, "contracts": {n: record(*c) for n, c in CONTRACTS.items()}}
    text = json.dumps(made, indent=1) + "\n"
    if "--check" not in sys.argv:
        MANIFEST.write_text(text)
        return
    kept = json.loads(MANIFEST.read_text())["contracts"]
    stale = sorted(n for n, r in made["contracts"].items() if kept.get(n) != r)
    if stale:
        raise SystemExit(f"runtime.json doesn't match the sources for: {', '.join(stale)}. Run script/runtime-manifest.py")


if __name__ == "__main__":
    main()
