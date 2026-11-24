#!/usr/bin/env python3
"""A pull request may tighten the task gate's data, never loosen it (UNB-300).

    gate_ratchet.py --base-ref HEAD^1 | --base-dir <checkout of the base branch>  [--head-dir .]

A pull request's merge commit has the base branch's tip as its first parent, so in the pull request check
`--base-ref HEAD^1` is the base the merge lands on (a checkout of fetch-depth 2 holds it).

Compares test-banks/gate's data on the pull request with its base branch and exits 1, naming each, when the pull
request loosens what the gate refuses. The gate reads these files from the tree it judges, so a pull request that
carries a regression could carry the edit that hides it, and every test in the repository passed on each of these
(red team of 25 Nov 2026, redteam/rt.py on 67de9750c):

  slice.json     a task taken out of the slice, or a reference verdict lowered from right
  promoted.json  the floor (pass_count) lowered, or a task right on the last promotion lowered or dropped
  bank.json      a task taken out of the bank; an existing task changed in any way but losing its `known` mark
                 (a `known` mark added makes its failure refuse nothing; a looser check or another source is the
                 same test made easier)
  rereads.json   a re-read that refused (regression, confirmed_wrong) taken out; a waiver (not_a_regression,
                 check_fault) of no answer, or without who read it, when and what they found
  reports.json   a report a person made taken out, or a task taken off it

A gate made stricter, a new task, a new report or a `known` mark taken off pass. Loosening the gate on purpose is a
person's decision, and a person's merge: no agent's pull request does it.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import pathlib
import subprocess
import sys

GATE = pathlib.Path("test-banks/gate")
REFUSING = {"regression", "confirmed_wrong"}
WAIVING = {"not_a_regression", "check_fault"}


def _load(root: pathlib.Path, name: str):
    p = root / GATE / name
    return json.loads(p.read_text(encoding="utf-8")) if p.exists() else None


def _at_ref(ref: str, name: str):
    p = subprocess.run(["git", "show", f"{ref}:{GATE / name}"], capture_output=True, text=True)
    if p.returncode != 0:
        if "does not exist" in p.stderr or "exists on disk, but not in" in p.stderr:
            return None
        raise SystemExit(f"::error::cannot read {ref}: {p.stderr.strip()}")
    return json.loads(p.stdout)


def _empty_shas() -> set[str]:
    return {hashlib.sha256(json.dumps(a, sort_keys=True, ensure_ascii=False).encode()).hexdigest()[:16]
            for a in (None, "", {}, [])}


def loosened(base: dict, head: dict) -> list[str]:
    """base, head: file name -> parsed JSON (None when absent). Each way head loosens the gate base held."""
    found = []

    bs, hs = base.get("slice.json"), head.get("slice.json")
    if bs:
        hs = hs or {}
        gone = [t for t in bs.get("ids", []) if t not in set(hs.get("ids", []))]
        if gone:
            found.append(f"slice.json: task(s) taken out of the slice: {', '.join(gone)}")
        hv = (hs.get("reference") or {}).get("verdicts") or {}
        lowered = [t for t, v in ((bs.get("reference") or {}).get("verdicts") or {}).items()
                   if v == "right" and hv.get(t) != "right"]
        if lowered:
            found.append(f"slice.json: reference verdict(s) lowered from right: {', '.join(lowered)}")

    bp, hp = base.get("promoted.json"), head.get("promoted.json")
    if bp:
        hp = hp or {}
        if (hp.get("pass_count") or 0) < (bp.get("pass_count") or 0):
            found.append(f"promoted.json: the floor lowered from {bp.get('pass_count')} to {hp.get('pass_count')}")
        hv = hp.get("verdicts") or {}
        lowered = [t for t, v in (bp.get("verdicts") or {}).items() if v == "right" and hv.get(t) != "right"]
        if lowered:
            found.append(f"promoted.json: task(s) right on {bp.get('build')} lowered or dropped: {', '.join(lowered)}")

    bb, hb = base.get("bank.json"), head.get("bank.json")
    if bb:
        htasks = {t["id"]: t for t in (hb or {}).get("tasks", [])}
        for t in bb.get("tasks", []):
            h = htasks.get(t["id"])
            if h is None:
                found.append(f"bank.json: task {t['id']} taken out of the bank")
                continue
            if h.get("known") and h.get("known") != t.get("known"):
                found.append(f"bank.json: task {t['id']} marked known ({h['known']}): its failure would refuse nothing")
            rest_b = {k: v for k, v in t.items() if k != "known"}
            rest_h = {k: v for k, v in h.items() if k != "known"}
            if rest_b != rest_h:
                fields = sorted(k for k in set(rest_b) | set(rest_h) if rest_b.get(k) != rest_h.get(k))
                found.append(f"bank.json: task {t['id']} changed ({', '.join(fields)}): an existing task changes only "
                             f"by losing its known mark")

    br, hr = base.get("rereads.json") or [], head.get("rereads.json") or []
    key = lambda r: (r.get("id"), r.get("answer_sha"))  # noqa: E731
    hkeys = {key(r): r for r in hr}
    for r in br:
        if r.get("finding") in REFUSING and (key(r) not in hkeys or hkeys[key(r)].get("finding") not in REFUSING):
            found.append(f"rereads.json: the {r.get('finding')} re-read of {r.get('id')} ({r.get('answer_sha')}) taken "
                         f"out or softened")
    bkeys = {key(r): r for r in br}
    empty = _empty_shas()
    for r in hr:
        if r.get("finding") not in WAIVING or bkeys.get(key(r)) == r:
            continue
        if r.get("answer_sha") in empty:
            found.append(f"rereads.json: a {r.get('finding')} waiver of {r.get('id')} names no answer "
                         f"({r.get('answer_sha')} is the sha of an empty one): it would clear every timeout unread")
        if not (r.get("by") and r.get("date") and r.get("note")):
            found.append(f"rereads.json: a {r.get('finding')} waiver of {r.get('id')} says nobody, no date or nothing read")

    bt, ht = base.get("reports.json"), head.get("reports.json")
    if bt:
        hreports = (ht or {}).get("reports", [])
        for rep in bt.get("reports", []):
            match = next((h for h in hreports if h.get("site") == rep.get("site") and h.get("said") == rep.get("said")),
                         None)
            if match is None:
                found.append(f"reports.json: the report on {rep.get('site')} by {rep.get('by')} taken out")
                continue
            gone = [t for t in rep.get("tasks", []) if t not in set(match.get("tasks", []))]
            if gone:
                found.append(f"reports.json: task(s) taken off the report on {rep.get('site')}: {', '.join(gone)}")
    return found


FILES = ("slice.json", "promoted.json", "bank.json", "rereads.json", "reports.json")


def main(argv: list[str]) -> int:
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    where = p.add_mutually_exclusive_group(required=True)
    where.add_argument("--base-ref")
    where.add_argument("--base-dir")
    p.add_argument("--head-dir", default=".")
    a = p.parse_args(argv)
    base = {n: (_at_ref(a.base_ref, n) if a.base_ref else _load(pathlib.Path(a.base_dir), n)) for n in FILES}
    if not any(base.values()):
        print(f"::error::no gate data at {a.base_ref or a.base_dir}: the base was not read, so nothing shows this "
              "loosens nothing")
        return 1
    head = {n: _load(pathlib.Path(a.head_dir), n) for n in FILES}
    found = loosened(base, head)
    for f in found:
        print(f"::error::{f}")
    print(f"GATE_DATA_LOOSENED: {len(found)}" if found else "GATE_DATA_HELD")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
