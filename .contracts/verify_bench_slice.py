#!/usr/bin/env python3
"""Verify a contract-native top-1k bench run from what it recorded (`test-banks/gate/bench_contracts.py`).

    verify_bench_slice.py --bench-dir DIR execution   every warm ran only after its cold passed, every passing warm
                                                      beat its cold's time, the ratchet passed, and each record is
                                                      contract-graph's own (its digest of the definition)
    verify_bench_slice.py --bench-dir DIR complete    every site settled (cold ran; a passing cold's warm ran) and the
                                                      ratchet holds; prints the tally and each confidently wrong answer
    verify_bench_slice.py --bench-dir DIR agentic     every passing warm answered with no browser, every bot wall went
                                                      to the node's captcha solver first, and the bench handed its
                                                      nodes a solver

Reads the bench directory only. Exit 0 with VERIFIED lines, else 1 naming each contract that breaks a rule.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys

GATE = Path(__file__).resolve().parents[1] / "test-banks" / "gate"
sys.path.insert(0, str(GATE))
import bench_contracts  # noqa: E402


def load(bench: Path) -> tuple[dict, dict, dict]:
    history = json.loads((bench / ".contract-runs" / "check-results.json").read_text())
    evidence = {p.stem: json.loads(p.read_text()) for p in (bench / "evidence").glob("*.json")}
    cfg = json.loads((bench / "bench-config.json").read_text())
    return history, evidence, cfg


def execution(bench: Path) -> list[str]:
    history, evidence, _ = load(bench)
    pairs = bench_contracts._site_contracts(bench)
    problems = []
    warm_passes = 0
    for site, (cold, twins) in sorted(pairs.items()):
        cold_st = history.get(cold, {}).get("status")
        if twins and cold_st is None:
            problems.append(f"{cold}: never ran")
            continue
        for warm in twins:
            warm_st = history.get(warm, {}).get("status")
            if cold_st != "PASS" and warm_st not in (None, "BLOCKED"):
                problems.append(f"{warm}: ran ({warm_st}) though its cold was {cold_st}")
            if warm_st == "PASS":
                warm_passes += warm.endswith("-warm")
                ev = evidence.get(warm, {})
                if not (isinstance(ev.get("wall_s"), (int, float)) and isinstance(ev.get("cold_wall_s"), (int, float))
                        and ev["wall_s"] < ev["cold_wall_s"]):
                    problems.append(f"{warm}: passed without beating its cold (warm {ev.get('wall_s')}s, cold {ev.get('cold_wall_s')}s)")
    if warm_passes == 0:
        problems.append("no site passed cold then warm: nothing shows the bench works")
    if history.get(bench_contracts.RATCHET, {}).get("status") != "PASS":
        problems.append(f"{bench_contracts.RATCHET}: {history.get(bench_contracts.RATCHET, {}).get('status', 'never ran')}")
    regressions = bench_contracts.contract_graph_module("regressions")
    if regressions is None:
        problems.append("contract-graph plugin not found: the records can't be checked as its own")
    else:
        loaded = regressions.load(bench)
        for name, row in history.items():
            if name in loaded and row.get("definition") != regressions.definition_digest(loaded[name]):
                problems.append(f"{name}: recorded under a digest contract-graph does not give its definition")
    return problems


def complete(bench: Path) -> list[str]:
    """The whole bench settled: every site's cold has a result, every passing cold's warm has one, and the ratchet
    holds. Prints the tally (and each confidently wrong answer, which the gate holds to zero) either way."""
    history, evidence, _ = load(bench)
    pairs = bench_contracts._site_contracts(bench)
    problems = []
    tally: dict[str, int] = {}
    for site, (cold, twins) in sorted(pairs.items()):
        cold_st = history.get(cold, {}).get("status")
        if cold_st is None:
            problems.append(f"{cold}: never ran")
            continue
        for warm in twins:
            if cold_st == "PASS" and history.get(warm, {}).get("status") is None:
                problems.append(f"{warm}: its cold passed but it never ran")
        outcome = evidence.get(cold, {}).get("outcome") or cold_st
        tally[outcome] = tally.get(outcome, 0) + 1
        for name in (cold, *twins):
            if evidence.get(name, {}).get("outcome") in ("confidently_wrong", "reply_audit"):
                print(f"{evidence[name]['outcome'].upper()} {name}")
    warm_pass = sum(1 for _, ts in pairs.values() for w in ts if w.endswith("-warm") and history.get(w, {}).get("status") == "PASS")
    none_pass = sum(1 for _, ts in pairs.values() for w in ts if w.endswith("-none") and history.get(w, {}).get("status") == "PASS")
    print(f"TALLY sites={len(pairs)} cold outcomes={dict(sorted(tally.items()))} warm passes={warm_pass} nonsense passes={none_pass}")
    if history.get(bench_contracts.RATCHET, {}).get("status") != "PASS":
        problems.append(f"{bench_contracts.RATCHET}: {history.get(bench_contracts.RATCHET, {}).get('status', 'never ran')}")
    return problems


def extras(bench: Path) -> list[str]:
    """The checks beyond cold then warm ran for real: a nonsense twin found nothing with no browser, every record went
    through the reply audit, and every floor site was asked again later on a fresh node, the ratchet naming exactly the
    floor sites that no longer pass."""
    history, evidence, _ = load(bench)
    pairs = bench_contracts._site_contracts(bench)
    problems = []
    nones = [w for _, ts in pairs.values() for w in ts if w.endswith("-none")]
    passed = [w for w in nones if history.get(w, {}).get("status") == "PASS"]
    if not passed:
        problems.append(f"no nonsense twin passed ({len(nones)} declared)")
    for w in passed:
        if evidence.get(w, {}).get("browsed"):
            problems.append(f"{w}: a passing nonsense twin opened the browser")
    unaudited = [n for n, ev in evidence.items() if "audit" not in ev]
    if unaudited:
        problems.append(f"{len(unaudited)} record(s) never went through the reply audit, e.g. {unaudited[0]}")
    for n, ev in sorted(evidence.items()):
        for a in ev.get("audit") or []:
            print(f"AUDIT {n}: {a}")
    floor = bench_contracts._read_floor(bench)["sites"]
    if not floor:
        problems.append("the floor is empty: nothing to recheck")
    for site, held in sorted(floor.items()):
        if not held.get("rechecked"):
            problems.append(f"{site}: on the floor but never rechecked")
    # The ratchet tells the truth: what it calls CHANGED is exactly the floor sites holding a contract that no longer
    # passes (a recheck that caught a site breaking is the ratchet working, not failing).
    import subprocess
    out = subprocess.run([sys.executable, str(GATE / "bench_contracts.py"), "ratchet", "--bench-dir", str(bench)],
                         capture_output=True, text=True).stdout
    said = {line.split()[1].replace("top1k:", "") for line in out.splitlines() if line.startswith("CHANGED ")}
    history = json.loads((bench / ".contract-runs" / "check-results.json").read_text())
    expected = {site for site, held in floor.items()
                if any(history.get(n, {}).get("status") != "PASS" for n in (held.get("cold"), *(held.get("twins") or [])))}
    if said != expected:
        problems.append(f"the ratchet called {sorted(said)} CHANGED where the records show {sorted(expected)}")
    for site in sorted(said):
        print(f"RATCHET_CAUGHT {site}")
    print(f"EXTRAS nonsense passes {len(passed)} of {len(nones)}; floor {len(floor)} rechecked "
          f"{sum(1 for h in floor.values() if h.get('rechecked'))}")
    return problems


def agentic(bench: Path) -> list[str]:
    _, evidence, cfg = load(bench)
    problems = []
    if not bench_contracts.solver_ready(cfg):
        problems.append(f"the bench hands its nodes no captcha solver (solver={cfg.get('solver')!r})")
    rows = {}
    results = bench / "results.jsonl"
    for line in results.read_text().splitlines() if results.is_file() else []:
        if line.strip():
            row = json.loads(line)
            rows[row["id"]] = row
    for name, ev in sorted(evidence.items()):
        if ev.get("phase") == "warm" and ev.get("passed") and ev.get("browsed"):
            problems.append(f"{name}: a passing warm opened the browser")
        if ev.get("outcome") in ("wall_unsolved", "wall_no_solver"):
            problems.append(f"{name}: {ev['outcome']} (a bot wall that never reached the solver)")
        if ev.get("wall_kind") in bench_contracts.SOLVER_WALL_KINDS and ev.get("solver") not in ("tried", "unsupported"):
            problems.append(f"{name}: a bot wall set aside with solver={ev.get('solver')}")
        row = rows.get(ev.get("task_id"))
        if row is not None and ev.get("passed"):
            off = [s.get("tool") for s in row.get("trace") or []
                   if s.get("tool") not in ("ToolSearch",) and not bench_contracts.run_gate.is_unbrowse_tool(str(s.get("tool")))]
            if off:
                problems.append(f"{name}: passed with tools other than the node's: {sorted(set(off))}")
    return problems


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--bench-dir", required=True)
    ap.add_argument("layer", choices=("execution", "agentic", "complete", "extras"))
    args = ap.parse_args()
    bench = Path(args.bench_dir).expanduser().resolve()
    if not (bench / ".contract-runs" / "check-results.json").is_file():
        print(f"NOT VERIFIED {args.layer}: no contract run recorded in {bench}")
        return 1
    problems = {"execution": execution, "agentic": agentic, "complete": complete, "extras": extras}[args.layer](bench)
    for p in problems:
        print(f"BROKEN {p}")
    if problems:
        print(f"NOT VERIFIED {args.layer}: {len(problems)} rule(s) broken in {bench}")
        return 1
    print(f"VERIFIED {args.layer}: {bench}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
