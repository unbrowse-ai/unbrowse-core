#!/usr/bin/env python3
"""The workload container's entrypoint: gives the three nodes their roles, then tells Antithesis setup is complete
and stays up so test commands can run here.

  node-1  the contributor: posts its opening bond, sets its fee, lists the shop's two routes (a search, and one that
          writes).
  node-2  a caller, and the seeder: deposits and makes an agent key with a cap.
  node-3  a caller: the same. The owner driver turns light mode on and off for it.

Setup runs before any fault, so it may wait as long as the nodes need. It is idempotent: a restarted workload
container finds the roles in its state and only signals again.
"""

import re
import subprocess
import sys
import time

sys.path.insert(0, "/opt/antithesis/test/v1/unbrowse")

import helper_nodes as N  # noqa: E402

FEE = 0.5
BOND_OPEN = 250_000
DEPOSIT = 100.0
CAP = 5.0


def say(*a):
    print("workload setup:", *a, flush=True)


def must(name, cmd, args, tries=60):
    """An owner command that has to work for the roles to stand: retried while the node or its chain settles."""
    last = None
    for _ in range(tries):
        try:
            status, reply = N.owner(name, cmd, args)
        except N.NodeDown as e:
            status, reply = 0, str(e)
        if status == 200:
            return reply
        last = (status, reply)
        time.sleep(3)
    raise SystemExit(f"{name} {cmd} {args}: {last}")


def main():
    N.wait(lambda: all(N.up(n) for n in N.NODES), 600) or sys.exit("the nodes never answered")
    N.wait(lambda: all(N.owner_token(n) for n in N.NODES), 120) or sys.exit("no owner token")
    if not N.recall("roles"):
        must("node-1", "post_bond", {"amount": BOND_OPEN})
        must("node-1", "set_pricing", {"fee": FEE, "auto": False, "floor": 0.1, "ceiling": 1.0})
        entries = {}
        for route in ("route-items", "route-cart"):
            listed = must("node-1", "list_route", {"id": route})
            entries[route] = listed["listing"]["entry_id"]
        N.remember("entries", entries)
        say("node-1 listed", entries)
        for name in N.CALLERS:
            must(name, "deposit", {"amount": DEPOSIT})
            made = must(name, "agent_create", {"name": "workload", "cap_unb": CAP, "days": 30})
            # The token is shown once, in the setup lines an agent is given (agents.rs `create`).
            token = re.search(r"UNBROWSE_AGENT_TOKEN=(\S+)", made["setup"]).group(1)
            a = made["agent"]
            if not a.get("tx"):
                say(name, "the agent key wasn't authorised on the chain; its calls are refused until it is")
            with N.db() as c:
                c.execute("INSERT OR REPLACE INTO agents VALUES (?, ?, ?, ?, ?)", (name, a["index"], a["address"].lower(), token, CAP))
            say(name, "agent", a["index"], a["address"])
        N.remember("roles", True)

    # Ready means each caller can see the contributor's listing for the shop. A node that can't yet is the network
    # still forming; setup gives it time but doesn't wait forever: finding each other is itself a property.
    def found(name):
        a = N.agents(name)[0]
        routes = N.agent(name, a["token"]).search("search items shop.example.com")
        return any(getattr(r, "remote", False) or str(getattr(r, "id", "")).startswith("0x") for r in routes)

    for name in N.CALLERS:
        say(name, "finds the listing" if N.wait(lambda: found(name), 240, every=3) else "doesn't find the listing yet")

    subprocess.run(["/usr/local/bin/setup-complete.sh"], check=True)
    say("setup complete")
    while True:
        time.sleep(3600)


if __name__ == "__main__":
    main()
