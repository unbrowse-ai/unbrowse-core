#!/usr/bin/env python3
"""Copies the forge artifacts the node embeds into ../unbrowse-node/app/contracts/, or checks them (`--check`).

The node doesn't compile Solidity: it deploys and calls the contracts from these artifacts (README "Building and
testing"), so an artifact copied from an older build deploys old code. Run after `FOUNDRY_PROFILE=v4 forge build` and
then `forge build`, or pass `--build` to run both first, in that order. `--check` writes nothing and fails,
naming each artifact whose ABI or code differs from the build's. Compiler metadata (the CBOR block solc appends to
every contract's code, nested contracts' too) is left out of the comparison: a comment changes it, and nothing a
deployment does.
"""
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent.parent
NODE = HERE.parent / "unbrowse-node/app/contracts"

# Every artifact the node embeds: its file in app/contracts/, then forge's source file and contract name.
# The coin contracts are listed in the order a deployment makes them (script/DeployLean.s.sol): Domains, RouteCoins,
# CoinStakes, CoinFetch, CoinBounties, CoinGraduation, then LeanSettlement.
ARTIFACTS = {
    "LeanSettlement": ("LeanSettlement.sol", "LeanSettlement"),
    "Domains": ("Domains.sol", "Domains"),
    "RouteCoins": ("RouteCoins.sol", "RouteCoins"),
    "CoinStakes": ("CoinStakes.sol", "CoinStakes"),
    "CoinFetch": ("CoinFetch.sol", "CoinFetch"),
    "CoinBounties": ("CoinBounties.sol", "CoinBounties"),
    "CoinGraduation": ("CoinGraduation.sol", "CoinGraduation"),
    # Not deployed on its own (CoinGraduation's constructor makes it), but its creation code is what the hook's CREATE2
    # salt is mined against, as script/DeployCoins.s.sol `mineHookSalt` does.
    "CoinInitGuardHook": ("CoinInitGuardHook.sol", "CoinInitGuardHook"),
    "UNB": ("UNB.sol", "UNB"),
    "USDC": ("USDC.sol", "USDC"),
    "UnbPool": ("Pool.sol", "UnbPool"),
    "V4UnbPool": ("V4UnbPool.sol", "V4UnbPool"),
}

# v4-core's PoolManager, built alone by `FOUNDRY_PROFILE=v4 forge build` (solc 0.8.26) into out/v4. The tests and the
# devnet deployment read it from there; it is not copied to the node (BUSL-1.1).
POOL_MANAGER = HERE / "out/v4/PoolManager.sol/PoolManager.json"


def build():
    """`FOUNDRY_PROFILE=v4 forge build`, then `forge build`: the order CI and the deployment use."""
    subprocess.run(["forge", "build"], cwd=HERE, check=True, env={**os.environ, "FOUNDRY_PROFILE": "v4"})
    subprocess.run(["forge", "build"], cwd=HERE, check=True)

# solc's metadata: a2 64 "ipfs" 58 22 <34 bytes> 64 "solc" 43 <3 bytes> 00 33.
METADATA = re.compile(r"a264697066735822[0-9a-f]{68}64736f6c6343[0-9a-f]{6}0033")


def built(name):
    source, contract = ARTIFACTS[name]
    return HERE / "out" / source / f"{contract}.json"


def code(artifact, key):
    return METADATA.sub(lambda m: "0" * len(m.group(0)), artifact[key]["object"].lower().removeprefix("0x"))


def differs(name):
    """What of `name`'s embedded artifact differs from the build's: its ABI, its creation code, its deployed code."""
    have = json.loads((NODE / f"{name}.json").read_text())
    want = json.loads(built(name).read_text())
    out = []
    if have["abi"] != want["abi"]:
        out.append("ABI")
    for key, what in (("bytecode", "creation code"), ("deployedBytecode", "deployed code")):
        if code(have, key) != code(want, key):
            out.append(what)
    return out


def main():
    if "--build" in sys.argv:
        build()
    if not POOL_MANAGER.exists():
        raise SystemExit("run FOUNDRY_PROFILE=v4 forge build first (or pass --build): no out/v4/PoolManager.sol")
    missing = [str(built(n).relative_to(HERE)) for n in ARTIFACTS if not built(n).exists()]
    if missing:
        raise SystemExit(f"run forge build first: no {', '.join(missing)}")
    if "--check" not in sys.argv:
        for name in ARTIFACTS:
            shutil.copyfile(built(name), NODE / f"{name}.json")
            print(f"copied {name}.json")
        return
    stale = {n: d for n in ARTIFACTS if (d := differs(n))}
    if stale:
        said = "; ".join(f"{n} ({', '.join(d)})" for n, d in stale.items())
        raise SystemExit(f"the node's contracts aren't this build's: {said}. Run script/artifacts.py and commit what it copies")
    print(f"the node's {len(ARTIFACTS)} contract artifacts are this build's")


if __name__ == "__main__":
    main()
