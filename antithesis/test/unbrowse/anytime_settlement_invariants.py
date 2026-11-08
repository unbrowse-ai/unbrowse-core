#!/usr/bin/env python3
"""Settlement's invariants checked while drivers and faults run: its UNB covers every wallet's stake, its USDC is
exactly what it owes, no line is paid twice or past its cap, the serving share reaches the server a line names and
nobody else, and earnings can always be withdrawn (helper_invariants.py). Beside them, two that are read the same
way: each owner has one ERC-8004 identity, and no receipt file ever shrinks. A chain that can't be read this time is
skipped.
"""

import helper_invariants

if __name__ == "__main__":
    helper_invariants.check()
    helper_invariants.identities()
    helper_invariants.ledgers()
