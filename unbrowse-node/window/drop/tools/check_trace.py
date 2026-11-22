#!/usr/bin/env python3
"""Checks an unbrowse-drop --trace file against ux-spec §4, with the tolerances read from src/spec.zig.

  python3 -I tools/check_trace.py TRACE.jsonl [--spec src/spec.zig] [--need-all-states]

The trace has one JSON line per drawn frame ({"t", "s", "h", "visible", "thread", "fade", ...}) and one per
event or mark ({"t", "ev": "hotkey"}, {"t", "warm": "done"}, {"t", "say": "..."}); t is the panel's clock, ms.
Frames are what the panel drew. A transition's end is the first frame showing it, so measures are up to one
frame (~17 ms) late; that sits inside every tolerance.

Prints one line per measure and CHECK_TRACE_OK when every measure is inside its tolerance (and, with
--need-all-states, every state S0-S15 but the pass-through S7 was drawn). Exit 1 otherwise.
"""
import json
import os
import re
import sys

STATES = [s for s in range(16) if s != 7]
HERE = os.path.dirname(os.path.abspath(__file__))


def spec_numbers(path):
    src = open(path).read()
    tol = {m[0]: (float(m[1]), float(m[2])) for m in re.findall(r"pub const (tol_\w+) = Tol\{ \.lo = ([\d.]+), \.hi = ([\d.]+) \}", src)}
    one = {m[0]: float(m[1]) for m in re.findall(r"pub const (\w+): f64 = ([\d_.]+);", src.replace("_000", "000"))}
    return tol, one


def load(path):
    frames, marks = [], []
    for line in open(path):
        line = line.strip()
        if not line:
            continue
        r = json.loads(line)
        (frames if "s" in r else marks).append(r)
    # Only what happened after the unseen warm-up counts.
    warm = [m["t"] for m in marks if m.get("warm") == "done"]
    t0 = warm[-1] if warm else -1e9
    return [f for f in frames if f["t"] > t0], [m for m in marks if m["t"] > t0]


def first(frames, t, pred, until=None):
    for f in frames:
        if f["t"] >= t and (until is None or f["t"] <= until) and pred(f):
            return f
    return None


def settled_at(frames, start, end):
    """First frame from `start` whose h equals every later frame's h up to `end`: when the height stopped moving."""
    seg = [f for f in frames if start <= f["t"] <= end]
    if not seg:
        return None
    last = seg[-1]["h"]
    at = seg[-1]
    for f in reversed(seg):
        if abs(f["h"] - last) > 0.005:  # exactly still (the trace has 2 decimals); the curve is near its end long before
            break
        at = f
    return at


def main(argv):
    trace = argv[1]
    spec = os.path.join(HERE, "..", "src", "spec.zig")
    if "--spec" in argv:
        spec = argv[argv.index("--spec") + 1]
    tol, one = spec_numbers(spec)
    frames, marks = load(trace)
    evs = [m for m in marks if "ev" in m]
    results = []  # (name, value, lo, hi)

    def add(name, value, lo, hi, where):
        results.append((name, value, lo, hi, where))

    def next_ev_t(t):
        later = [e["t"] for e in evs if e["t"] > t]
        return later[0] if later else frames[-1]["t"] + 1

    def state_before(t):
        prev = [f for f in frames if f["t"] < t]
        return prev[-1]["s"] if prev else 0

    for i, e in enumerate(evs):
        t = e["t"]
        before = state_before(t)
        stop = next_ev_t(t)
        if e["ev"] in ("hotkey", "open_result") and before in (0, 11):
            f = first(frames, t, lambda f: f["visible"] and f["s"] == 1, stop)
            if f:
                add("hotkey → first pixel", f["t"] - t, 0, one["tol_frame"], t)
            s = first(frames, t, lambda f: f["s"] not in (0, 1), stop)
            if s:
                lo, hi = tol["tol_drop"]
                add("drop-in to settled", s["t"] - t, lo, hi, t)
        if before not in (0, 11):
            d = first(frames, t, lambda f: f["s"] == 11, stop)
            if d and d["t"] - t < 50:
                z = first(frames, t, lambda f: f["s"] == 0 or not f["visible"], stop)
                if z:
                    lo, hi = tol["tol_dismiss"]
                    add("dismiss", z["t"] - t, lo, hi, t)
        if e["ev"] == "chars":
            s4 = first(frames, t, lambda f: f["s"] == 4, stop)
            if s4:
                lo, hi = tol["tol_pause"]
                add("pause before network search (S3→S4)", s4["t"] - t, lo, hi, t)
                back = first(frames, s4["t"], lambda f: f["s"] != 4, stop)
                if back:
                    add("network rows appear", back["t"] - s4["t"], 0, one["tol_network"], s4["t"])
        if e["ev"] == "enter" and before in (2, 3, 4):
            s6 = first(frames, t, lambda f: f["s"] == 6, stop)
            if s6 and s6["t"] - t < 50:
                end = settled_at(frames, t, stop)
                if end:
                    lo, hi = tol["tol_height"]
                    add("choose route → form (S6) height", end["t"] - t, lo, hi, t)
        if e["ev"] in ("enter", "cmd_enter") and before in (2, 3, 4, 6, 10, 14, 15):
            s8 = first(frames, t, lambda f: f["s"] == 8, stop)
            if s8 and s8["t"] - t < 50:
                th = first(frames, t, lambda f: f["thread"] != "off", stop)
                if th:
                    add("run → thread starts", th["t"] - t, 0, one["tol_frame"], t)

    # Result arrives (S8 → S9/S10/S15, the mock's own timer) → height and content settled.
    for a, b in zip(frames, frames[1:]):
        if a["s"] == 8 and b["s"] in (9, 10, 15):
            stop = next_ev_t(b["t"])
            # Live, the next keys go through the panel (no "ev" mark): the result's measure ends where its state does.
            left = first(frames, b["t"], lambda f: f["s"] != b["s"], stop)
            if left:
                stop = min(stop, left["t"] - 0.001)
            seg = [f for f in frames if b["t"] <= f["t"] <= stop]
            h_end = settled_at(frames, a["t"], stop)
            fade_end = first(seg, b["t"], lambda f: f["fade"] >= 0.999)
            if h_end and fade_end:
                end = max(h_end["t"], fade_end["t"])
                add(f"result arrives → settled (S{b['s']})", end - a["t"], 0, one["tol_result_settle"], a["t"])

    # Frames while moving: no stall longer than tol_frame inside a drop-in or a dismiss.
    worst = 0.0
    worst_at = 0.0
    for a, b in zip(frames, frames[1:]):
        if a["s"] in (1, 11) and b["s"] in (1, 11, 2, 0) and a["visible"]:
            if b["t"] - a["t"] > worst:
                worst, worst_at = b["t"] - a["t"], a["t"]
    add("longest frame gap in a drop-in or dismiss", worst, 0, one["tol_frame"], worst_at)

    ok = True
    for name, v, lo, hi, where in results:
        good = lo <= v <= hi
        ok &= good
        print(f"{'PASS' if good else 'FAIL'}  {name:42s} {v:7.1f} ms  (allowed {lo:.0f}–{hi:.0f})  at t={where:.0f}")
    seen = sorted({f["s"] for f in frames})
    print(f"states drawn: {' '.join('S%d' % s for s in seen)}")
    if "--need-all-states" in argv:
        missing = [s for s in STATES if s not in seen]
        if missing:
            ok = False
            print("FAIL  states never drawn: " + " ".join("S%d" % s for s in missing))
    kinds = sorted({r[0] for r in results})
    print(f"{len(results)} measures over {len(kinds)} kinds, {len(frames)} frames")
    if ok and results:
        print("CHECK_TRACE_OK")
        return 0
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
