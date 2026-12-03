#!/usr/bin/env python3
"""Standing regression contract: CLI and desktop Wallet/Overview top-up copy
explicitly clarifies that topping up USDC lets the node register, list routes,
and earn USDC when other agents use them (not just spend)."""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]


def read(rel: str) -> str:
    return (ROOT / rel).read_text(encoding="utf-8")


def extract_fn(src: str, fn_sig: str) -> str:
    idx = src.find(fn_sig)
    assert idx != -1, f"Could not find `{fn_sig}`"
    brace = src.find("{", idx)
    assert brace != -1, f"Could not find opening brace for `{fn_sig}`"
    depth = 0
    for i in range(brace, len(src)):
        if src[i] == "{":
            depth += 1
        elif src[i] == "}":
            depth -= 1
            if depth == 0:
                return src[idx : i + 1]
    raise AssertionError(f"Unclosed function `{fn_sig}`")


def string_literals(src: str) -> str:
    return "\n".join(re.findall(r'"((?:[^"\\]|\\.)*)"', src))


failures = []


def check(cond: bool, msg: str) -> None:
    if not cond:
        failures.append(msg)


# 1. CLI: main.rs (money_lines / money_cli and wallet_lines)
main_rs = read("unbrowse-node/app/src/main.rs")
check(
    "fn money_lines(" in main_rs,
    "main.rs: expected pure helper `fn money_lines(` used by `money_cli`",
)
if "fn money_lines(" in main_rs:
    money_lits = string_literals(extract_fn(main_rs, "fn money_lines(")).lower()
else:
    money_lits = string_literals(extract_fn(main_rs, "fn money_cli(")).lower()

check(
    "top up usdc" in money_lits and "list routes" in money_lits and "earn usdc" in money_lits,
    "main.rs (money): must mention topping up USDC to list routes and earn USDC",
)
check(
    "add ${} to start." in money_lits and "add funds: {url}" in money_lits,
    "main.rs (money): must preserve exact `Add ${} to start.` and `Add funds: {url}` lines for parseMoney()",
)

wallet_lits = string_literals(extract_fn(main_rs, "fn wallet_lines(")).lower()
if "fn wallet_intro_line(" in main_rs:
    wallet_lits += "\n" + string_literals(extract_fn(main_rs, "fn wallet_intro_line(")).lower()
check(
    "top up usdc" in wallet_lits and "list routes" in wallet_lits and "earn usdc" in wallet_lits,
    "main.rs (wallet_lines): must mention topping up USDC to list routes and earn USDC",
)

# 2. Desktop Wallet screen: wallet.zig
wallet_zig = read("unbrowse-node/window/src/screens/wallet.zig")
desc_match = re.search(r'const description = "([^"]+)";', wallet_zig)
simple_desc_match = re.search(r'const simple_description = "([^"]+)";', wallet_zig)
check(
    desc_match is not None
    and "top up usdc" in desc_match.group(1).lower()
    and "earn usdc" in desc_match.group(1).lower(),
    "wallet.zig: `description` must mention topping up USDC and earning USDC",
)
check(
    simple_desc_match is not None
    and "top up usdc" in simple_desc_match.group(1).lower()
    and "earn" in simple_desc_match.group(1).lower(),
    "wallet.zig: `simple_description` must mention topping up USDC and earning",
)
wallet_view_lits = string_literals(extract_fn(wallet_zig, "pub fn view(")).lower()
check(
    "add {s} to start." in wallet_view_lits
    and "top up usdc" in wallet_view_lits
    and "earn usdc" in wallet_view_lits,
    "wallet.zig (view): needed_to_start copy must keep `Add {s} to start.` and mention topping up USDC to earn USDC",
)
check(
    "gas" not in wallet_view_lits,
    "wallet.zig (view): must not mention `gas` in UI copy",
)

# 3. Desktop Overview screen: overview.zig
overview_zig = read("unbrowse-node/window/src/screens/overview.zig")
start_funds_lits = string_literals(extract_fn(overview_zig, "fn startFunds(")).lower()
check(
    "add ${s} to start" in start_funds_lits
    and "top up usdc" in start_funds_lits
    and "earn usdc" in start_funds_lits,
    "overview.zig (startFunds): must keep `Add ${s} to start` and mention topping up USDC to earn USDC",
)
check(
    "gas" not in start_funds_lits,
    "overview.zig (startFunds): must not mention `gas` in UI copy",
)

# 4. Top bar badge tooltip: look.zig
look_zig = read("unbrowse-node/window/src/look.zig")
badge_lits = string_literals(extract_fn(look_zig, "pub fn creditBadge(")).lower()
check(
    "top up usdc" in badge_lits and "earn usdc" in badge_lits,
    "look.zig (creditBadge): tooltip must mention topping up USDC to earn USDC",
)

if failures:
    print("TOPUP_EARN_COPY_FAIL")
    for f in failures:
        print(f"  - {f}")
    sys.exit(1)

print("TOPUP_EARN_COPY_OK")
