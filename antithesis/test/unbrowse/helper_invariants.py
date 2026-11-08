"""The settlement invariants, read from the chain (and, for what a line was, from the payers' own receipt files):

  settlement-unb-covers-every-stake             UNB held >= every wallet's own UNB here (`unbOf`: its stake on routes,
                                                stake still cooling included, and what cooled off and isn't withdrawn)
  settlement-usdc-equals-its-liabilities        USDC held == deposits + escrow + earnings not withdrawn + burn buffer +
                                                platform share owed + the USDC every route pool holds
  each-line-is-paid-at-most-once                no line claimed more often than it was signed; claimed <= cap, <= signed
  serving-share-pays-the-node-that-served       a claimed line's serving share is credited to each server it names, and
                                                nobody else is credited at the claim: not its payer, its keys or its
                                                contributor, whose share goes whole to the route's pool
  earnings-stay-withdrawable                    withdrawEarned fits the block gas limit for every earner

These are the forge invariants of unbrowse-settlement/test/lean/Invariants.t.sol, checked on the deployment the nodes
really use, under the traffic they really make. Every chain read is pinned to one block so a block mined between
two reads can't make the sums disagree. The receipt files are read after that block is fixed: a line is written before
it can be claimed, so the files then hold every line the chain had claimed, and every server those lines name.

`check()` emits each assertion from one call site, so the anytime and finally commands share them.
"""

from antithesis.assertions import always, always_greater_than_or_equal_to, always_less_than_or_equal_to, always_or_unreachable, reachable, sometimes, unreachable

import helper_chain as C
import helper_nodes as N

USDC_UNITS = 10**6
# The serving share of a line: HOLDERS_PCT (private in LeanSettlement.sol) of its amount, split equally among the
# distinct servers it names, of its first MAX_SERVERS, that aren't its payer or one of the payer's agent keys.
HOLDERS_PCT = 5
ZERO = "0x" + "0" * 40


def check():
    """Runs every settlement invariant once. Returns False when the chain couldn't be read (a fault): nothing judged."""
    try:
        return _check()
    except (C.ChainError, OSError) as e:  # a partition, a restart: the chain wasn't read, so nothing is judged
        print(f"settlement check skipped this round: {e}", flush=True)
        return False
    except (AttributeError, KeyError, ValueError, TypeError) as e:
        # The chain answered, in a shape these checks don't read: a harness that no longer matches the contracts.
        unreachable("the settlement invariants read the contracts in the shape they have", {"error": str(e)[:300]})
        return False


def _check():
    c = C.contracts()
    s, usdc, unb, st = c["settlement"], c["usdc"], c["unb"], c["stakes"]
    at = C.block_number()
    if C.rolled_back(at):
        print("settlement check skipped: the chain restarted from an older state", flush=True)
        return False

    claimed = s.logs("Claimed", at)
    collected = s.logs("PoolCollected", at)
    withdrawn = s.logs("EarnedWithdrawn", at)
    # contributor and domain of every entry known, as the chain has them at `at` (there is no listing event).
    known = {e: s.call("entry", e, block=at) for e in C.entries_known(s, at)}
    agents = N.agents()

    # The payers' receipt lines, read now that `at` is fixed. A file caught mid-write is read again next round.
    lines = {}
    try:
        for name in N.CALLERS:
            for idx, epoch, line in N.receipts(name):
                lines.setdefault((name, idx), []).append((epoch, line))
    except ValueError as e:
        print(f"settlement check skipped: a receipt file didn't read whole: {e}", flush=True)
        return False

    wallets = {N.PLATFORM, *N.OWNER.values()}
    wallets |= {a["address"] for a in agents}
    wallets |= {v.contributor.lower() for v in known.values() if int(v.contributor, 16)}
    for ev, field in (("Deposited", "payer"), ("UnbIn", "wallet"), ("UnbWithdrawn", "wallet")):
        wallets |= {l[field].lower() for l in s.logs(ev, at)}
    wallets |= {l["wallet"].lower() for l in collected} | {l["who"].lower() for l in withdrawn}
    wallets |= {l["wallet"].lower() for l in st.logs("Staked", at)}
    # A serving share is credited with no event (`_payHolders`): its earners are the servers the lines name.
    wallets |= {h.lower() for ls in lines.values() for _e, l in ls for h in l.get("holders") or []}
    wallets.discard(ZERO)

    # settlement-unb-covers-every-stake
    staked = sum(s.call("unbOf", w, block=at)[0] for w in wallets)
    held_unb = unb.call("balanceOf", s.address, block=at)[0]
    always_greater_than_or_equal_to(held_unb, staked, "Settlement's UNB covers every wallet's stake and what cooled off its routes", {"block": at, "held": held_unb, "staked": staked})

    # settlement-usdc-equals-its-liabilities
    deposits = sum(s.call("account", w, block=at).balance for w in wallets)
    domains = {v.domainHash for v in known.values() if int(v.domainHash, 16)}
    escrow = sum(s.call("escrow", d, block=at)[0] for d in domains)
    earned = {w: s.call("earnedOf", w, block=at)[0] for w in wallets}
    burn_buffer = s.call("burnBuffer", block=at)[0]
    platform_owed = s.call("platformOwed", block=at)[0]
    # Only a claimed line adds to a route pool's USDC, and each that does emits `Pooled`; collections and the idle part
    # bought for the route's bounty leave it (`RoutePool.take`, `takeIdle`), so `held` is what it still holds.
    routes = {l["route"].lower() for l in st.logs("Pooled", at)}
    routes |= {s.call("entryRoute", e, block=at)[0].lower() for e in known}
    pooled = sum(st.call("routePool", r, block=at).held for r in routes)
    held_usdc = usdc.call("balanceOf", s.address, block=at)[0]
    owed = deposits + escrow + sum(earned.values()) + burn_buffer + platform_owed + pooled
    always(held_usdc == owed, "Settlement's USDC equals its deposits, escrow, earnings, burn buffer, platform share owed and route pools", {"block": at, "held": held_usdc, "deposits": deposits, "escrow": escrow, "earned": sum(earned.values()), "burn_buffer": burn_buffer, "platform_owed": platform_owed, "pooled": pooled})

    # Which payer each agent key is, from the workload's own record of the keys it made.
    payer_of = {a["address"]: N.OWNER[a["node"]] for a in agents}
    index_of = {a["address"]: (a["node"], a["idx"]) for a in agents}

    def signed_lines(agent, entry, index, epochs=None):
        name, idx = index_of.get(agent, (None, None))
        return [
            (e, l)
            for e, l in lines.get((name, idx), [])
            if l.get("passed") and str(l.get("entry", "")).lower() == entry and l.get("index") == index and (epochs is None or e in epochs)
        ]

    def claimable_epochs(block):
        """The voucher epochs a claim mined in `block` can be for: the block's epoch and the one before (the window)."""
        # The contract's own epoch at that block, however it counts them (spec R0.7 counts in blocks; the code may not).
        now = s.call("epoch", block=block)[0]
        return {now, now - 1}

    # each-line-is-paid-at-most-once
    times = {}
    for ev in claimed:
        key = (ev["payer"].lower(), ev["agent"].lower(), ev["entryId"].lower(), ev["index"])
        times[key] = times.get(key, 0) + 1
    sometimes(len(claimed) > 0, "a passed line was claimed on chain", {"claimed": len(claimed)})
    for (payer, agent, entry, index), n in times.items():
        if agent not in index_of:
            continue  # a key this workload didn't make: nothing on disk to compare with
        always_less_than_or_equal_to(n, len(signed_lines(agent, entry, index)), "no receipt line is claimed more often than it was signed", {"payer": payer, "agent": agent, "entry": entry, "index": index})
    for agent, (name, idx) in index_of.items():
        payer = N.OWNER[name]
        signed_units = sum(round(l["amount"] * USDC_UNITS) for _e, l in lines.get((name, idx), []) if l.get("passed"))
        paid_units = sum(ev["amount"] for ev in claimed if ev["agent"].lower() == agent)
        always_less_than_or_equal_to(paid_units, signed_units, "an agent key is never paid out more than its node signed for", {"agent": agent})
        for epoch in sorted({e for e, _l in lines.get((name, idx), [])}):
            got = s.call("claimedOf", payer, agent, epoch, block=at)[0]
            cap = s.call("termsFor", payer, agent, epoch, block=at)[0]
            always_less_than_or_equal_to(got, cap, "the claims of an epoch never pass its agent key's cap", {"agent": agent, "epoch": epoch})

    # serving-share-pays-the-node-that-served. A serving share is credited to `earnedOf` with no event, so what a block's
    # claims credited a wallet is read from the chain: its `earnedOf` at the block less at the block before, less what
    # it collected from route pools in that block and plus what it withdrew there (the only other moves of `earnedOf`).
    # The whole contributor share goes to the route's pool (`Pooled`), so a claim credits nobody but the servers named.
    contributor_of = {e: v.contributor.lower() for e, v in known.items()}
    max_servers = s.call("MAX_SERVERS", block=at)[0]
    moved = {}
    for l in collected:
        k = (l["block"], l["wallet"].lower())
        moved[k] = moved.get(k, 0) + l["amount"]
    for l in withdrawn:
        k = (l["block"], l["who"].lower())
        moved[k] = moved.get(k, 0) - l["amount"]
    by_block = {}
    for ev in claimed:
        by_block.setdefault(ev["block"], []).append(ev)
    for b, evs in sorted(by_block.items()):
        try:
            epochs = claimable_epochs(b)
            share = {}  # each server a line in this block names, and the least it must be credited for them
            watched = set()  # the block's payers, their keys and its entries' contributors: credited nothing unless named
            apart = True  # whether every line this block claimed is told apart on disk, so who it names is known
            for ev in evs:
                payer, agent, entry = ev["payer"].lower(), ev["agent"].lower(), ev["entryId"].lower()
                own = {payer, agent} | {a for a, p in payer_of.items() if p == payer}
                watched |= own | {contributor_of.get(entry) or ZERO}
                # Indexes restart in each epoch's file: a line is told apart only when one claimable epoch has it.
                candidates = signed_lines(agent, entry, ev["index"], epochs)
                if len(candidates) != 1:
                    apart = False
                    continue
                servers = []
                for h in (candidates[0][1].get("holders") or [])[:max_servers]:
                    h = h.lower()
                    if h not in own and h != ZERO and h not in servers:
                        servers.append(h)
                each = ev["amount"] * HOLDERS_PCT // 100 // len(servers) if servers else 0
                for h in servers:
                    share[h] = share.get(h, 0) + each
            credited = {}
            for w in sorted((watched | set(share)) - {ZERO}):
                credited[w] = s.call("earnedOf", w, block=b)[0] - s.call("earnedOf", w, block=b - 1)[0] - moved.get((b, w), 0)
        except C.ChainError as e:
            print(f"serving share of block {b} not judged: {e}", flush=True)  # a state the chain no longer serves
            continue
        for h, want in share.items():
            if want:
                always_or_unreachable(credited[h] >= want, "the serving share of a claimed line is credited to the server it names", {"block": b, "server": h, "credited": credited[h], "share": want})
        sometimes(any(share.values()), "a claimed line named a server other than its payer", {"block": b})
        if not apart:
            continue  # a line this block paid isn't told apart on disk: who it names is unknown
        for w, got in credited.items():
            always_or_unreachable(got == share.get(w, 0), "a claim credits each server it names its serving share and nobody else, not its payer, its keys or its contributor", {"block": b, "wallet": w, "credited": got, "share": share.get(w, 0)})

    # earnings-stay-withdrawable
    limit = C.block_gas_limit()
    nothing = "0x" + C.keccak256(b"NothingEarned()")[:4].hex()
    for w, owed_w in earned.items():
        if owed_w == 0:
            continue
        reachable("an earner had earnings to withdraw", {"wallet": w, "earned": owed_w})
        try:
            gas = s.estimate("withdrawEarned", w)
        except C.ChainError as e:
            # Withdrawn meanwhile is fine; any other failure is the withdrawal not fitting or reverting.
            always_or_unreachable(nothing in str(e) or "NothingEarned" in str(e), "withdrawing earnings never fails for an earner who has some", {"wallet": w, "error": str(e)[:300]})
            continue
        always_less_than_or_equal_to(gas, limit, "withdrawing earnings fits in a block", {"wallet": w})
    sometimes(True, "the settlement invariants were all checked on the chain", {"block": at})
    return True


REGISTRY = "0x8004A818BFB912233c491871b3d84c89A494BD9e"


def identities():
    """one-erc8004-identity-per-owner: each node's owner registers one ERC-8004 identity, however its boots and
    republishes interleave. Read from the registry's own `Registered` logs."""
    topic = "0x" + C.keccak256(b"Registered(uint256,string,address)").hex()
    try:
        logs = C.rpc("eth_getLogs", [{"address": REGISTRY, "fromBlock": "0x0", "toBlock": "latest", "topics": [topic]}], timeout=30)
    except C.ChainError:
        return
    count = {}
    for l in logs:
        owner = "0x" + l["topics"][2][-40:]
        count[owner] = count.get(owner, 0) + 1
    for name, owner in N.OWNER.items():
        always_less_than_or_equal_to(count.get(owner, 0), 1, "an owner registers at most one ERC-8004 identity", {"node": name})


def ledgers():
    """receipt-ledger-never-shrinks: a receipt file only grows. The workload keeps each file's high-water mark; a
    file read shorter than its mark lost lines (and their indexes would be signed again)."""
    marks = N.recall("ledger-marks", {})
    for name in N.CALLERS:
        try:
            lines = N.receipts(name)
        except (OSError, ValueError):
            continue  # caught mid-write: next time
        sizes = {}
        for idx, epoch, _l in lines:
            sizes[f"{name}/{idx}-{epoch}"] = sizes.get(f"{name}/{idx}-{epoch}", 0) + 1
        for k, n in sizes.items():
            always_greater_than_or_equal_to(n, marks.get(k, 0), "a receipt file never holds fewer lines than it once did", {"file": k})
            marks[k] = max(n, marks.get(k, 0))
        for k in [k for k in marks if k.startswith(f"{name}/") and k not in sizes]:
            unreachable("a receipt file that held lines is lost", {"file": k})
    N.remember("ledger-marks", marks)
