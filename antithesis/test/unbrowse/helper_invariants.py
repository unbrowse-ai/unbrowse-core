"""The settlement invariants, read from the chain (and, for what a line was, from the payers' own receipt files):

  settlement-unb-covers-every-bond              UNB held >= every wallet's own UNB here (its stake and what cooled out of the bond)
  settlement-usdc-equals-its-liabilities        USDC held == deposits + escrow + vesting + burn buffer
  each-line-is-paid-at-most-once                no line claimed more often than it was signed; claimed <= cap, <= signed
  serving-share-pays-the-node-that-served       a claimed line's serving share reaches the server it names, and a
                                                payer never earns from its own line
  vesting-stays-withdrawable                    withdrawVested fits the block gas limit for every earner

These are the forge invariants of unbrowse-settlement/test/lean/Invariants.t.sol, checked on the deployment the nodes
really use, under the traffic they really make. Every chain read is pinned to one block so a block mined between
two reads can't make the sums disagree. The receipt files are read after the chain: a line is written before it can
be claimed, so the files then hold every line the chain had claimed.

`check()` emits each assertion from one call site, so the anytime and finally commands share them.
"""

from antithesis.assertions import always, always_greater_than_or_equal_to, always_less_than_or_equal_to, always_or_unreachable, reachable, sometimes, unreachable

import helper_chain as C
import helper_nodes as N

USDC_UNITS = 10**6
# bond.withheld_share in papers/params.toml (spec §85, R6.9): half of each claim of a wallet that lists.
WITHHELD_SHARE_BPS = 5_000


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
    s, usdc, unb = c["settlement"], c["usdc"], c["unb"]
    at = C.block_number()
    if C.rolled_back(at):
        print("settlement check skipped: the chain restarted from an older state", flush=True)
        return False

    claimed = s.logs("Claimed", at)
    # contributor and domain of every entry known, as the chain has them at `at` (there is no listing event).
    known = {e: s.call("entry", e, block=at) for e in C.entries_known(s, at)}
    wallets = {N.PLATFORM, *N.OWNER.values()}
    for ev, field in (("Deposited", "payer"), ("Vesting", "who"), ("BondWithheld", "identity"), ("BondFilled", "identity"), ("Joined", "identity")):
        wallets |= {l[field].lower() for l in s.logs(ev, at)}
    agents = N.agents()
    wallets |= {a["address"] for a in agents}

    # settlement-unb-covers-every-bond
    bonded = 0
    for w in wallets:
        # `filled` is the wallet's own UNB held here: its stake and what cooled out of the bond (Invariants.t.sol bonded()).
        bonded += s.call("bondOf", w, block=at).filled
    held_unb = unb.call("balanceOf", s.address, block=at)[0]
    always_greater_than_or_equal_to(held_unb, bonded, "Settlement's UNB covers every bond and everything unbonding", {"block": at})

    # settlement-usdc-equals-its-liabilities
    deposits = sum(s.call("account", w, block=at)[0] for w in wallets)
    domains = {v.domainHash for v in known.values() if int(v.domainHash, 16)}
    escrow = sum(s.call("escrow", d, block=at)[0] for d in domains)
    vesting = {w: s.call("vestingOf", w, block=at)[0] + s.call("vestedOf", w, block=at)[0] for w in wallets}
    burn_buffer = s.call("burnBuffer", block=at)[0]
    held_usdc = usdc.call("balanceOf", s.address, block=at)[0]
    owed = deposits + escrow + sum(vesting.values()) + burn_buffer
    always(held_usdc == owed, "Settlement's USDC equals its deposits, escrow, vesting and burn buffer", {"block": at, "held": held_usdc, "deposits": deposits, "escrow": escrow, "vesting": sum(vesting.values()), "burn_buffer": burn_buffer})

    # Which payer each agent key is, from the workload's own record of the keys it made.
    payer_of = {a["address"]: N.OWNER[a["node"]] for a in agents}
    index_of = {a["address"]: (a["node"], a["idx"]) for a in agents}
    lines = {}
    for name in N.CALLERS:
        for idx, epoch, line in N.receipts(name):
            lines.setdefault((name, idx), []).append((epoch, line))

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

    # serving-share-pays-the-node-that-served
    contributor_of = {e: v.contributor.lower() for e, v in known.items()}
    for tx in sorted({ev["tx"] for ev in claimed}):
        r = C.receipt(tx)
        if not r:
            continue
        vest_topic, withheld_topic = s.topic("Vesting"), s.topic("BondWithheld")
        earned = {"0x" + l["topics"][1][-40:] for l in r["logs"] if l["address"].lower() == s.address.lower() and l["topics"][0] in (vest_topic, withheld_topic)}
        named, may_earn = set(), set()
        epochs = claimable_epochs(int(r["blockNumber"], 16))
        for ev in (e for e in claimed if e["tx"] == tx):
            payer, agent, entry = ev["payer"].lower(), ev["agent"].lower(), ev["entryId"].lower()
            own = {payer} | {a for a, p in payer_of.items() if p == payer}
            may_earn.add(contributor_of.get(entry, ""))
            # Indexes restart in each epoch's file: a line is told apart only when one claimable epoch has it.
            candidates = signed_lines(agent, entry, ev["index"], epochs)
            if len(candidates) != 1:
                continue
            for _e, line in candidates:
                for h in line.get("holders") or []:
                    h = h.lower()
                    if h not in own and h != "0x" + "0" * 40:
                        named.add(h)
                        may_earn.add(h)
        for h in named:
            always_or_unreachable(h in earned, "the serving share of a claimed line reaches the server it names", {"tx": tx, "server": h})
        sometimes(len(named) > 0, "a claimed line named a server other than its payer", {"tx": tx})
        for w in earned:
            if any(len(signed_lines(e["agent"].lower(), e["entryId"].lower(), e["index"], epochs)) != 1 for e in claimed if e["tx"] == tx):
                break  # a line this claim paid isn't told apart on disk: who it names is unknown
            always_or_unreachable(w in may_earn, "nobody earns from a claim but its contributors and the servers its lines name", {"tx": tx, "earner": w})

    # withholding-follows-the-stake-only-bond (spec §85): only a wallet that lists has earnings withheld (R6.8), and
    # from each of its claims exactly ⌊s·c⌋ is withheld and the rest paid (R6.9), with s = bond.withheld_share. The
    # claim `c` of a wallet in one claim transaction is what it was paid (Vesting) plus what was withheld; one unit of
    # rounding per line the transaction claimed is allowed, since the spec floors per claim and a batch holds several.
    listers = {v.contributor.lower() for v in known.values() if int(v.contributor, 16)}
    vest_ev, withheld_ev = s.events["Vesting"], s.events["BondWithheld"]
    for tx in sorted({ev["tx"] for ev in claimed}):
        r = C.receipt(tx)
        if not r:
            continue
        lines_in_tx = sum(1 for ev in claimed if ev["tx"] == tx)
        paid, withheld = {}, {}
        for l in r["logs"]:
            if l["address"].lower() != s.address.lower():
                continue
            if l["topics"][0] == s.topic("Vesting"):
                v = s.decode_log(vest_ev, l)
                paid[v["who"].lower()] = paid.get(v["who"].lower(), 0) + v["amount"]
            elif l["topics"][0] == s.topic("BondWithheld"):
                v = s.decode_log(withheld_ev, l)
                withheld[v["identity"].lower()] = withheld.get(v["identity"].lower(), 0) + v["usdcWithheld"]
        for w, amount in withheld.items():
            if w not in listers:
                always(amount == 0, "a wallet that never listed has none of its earnings withheld (R6.8)", {"tx": tx, "wallet": w, "withheld": amount})
        for w in listers:
            c_ = paid.get(w, 0) + withheld.get(w, 0)
            if c_ == 0:
                continue
            want = (c_ * WITHHELD_SHARE_BPS) // 10_000
            got = withheld.get(w, 0)
            always(abs(got - want) <= lines_in_tx, "a listing wallet's claim has exactly half withheld and the rest paid (R6.9)", {"tx": tx, "wallet": w, "claim": c_, "withheld": got, "want": want})
            sometimes(got > 0, "a listing wallet's claim was withheld into stake on its routes", {"tx": tx})

    # vesting-stays-withdrawable
    limit = C.block_gas_limit()
    nothing = "0x" + C.keccak256(b"NothingVested()")[:4].hex()
    for w, total in vesting.items():
        if s.call("vestedOf", w, block=at)[0] == 0:
            continue
        reachable("an earner had vested earnings to withdraw", {"wallet": w, "vesting": total})
        try:
            gas = s.estimate("withdrawVested", w)
        except C.ChainError as e:
            # Withdrawn meanwhile is fine; any other failure is the withdrawal not fitting or reverting.
            always_or_unreachable(nothing in str(e) or "NothingVested" in str(e), "withdrawing vested earnings never fails for an earner who has some", {"wallet": w, "error": str(e)[:300]})
            continue
        always_less_than_or_equal_to(gas, limit, "withdrawing vested earnings fits in a block", {"wallet": w})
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
