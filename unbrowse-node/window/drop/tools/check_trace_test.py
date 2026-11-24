"""check_trace.py on made-up traces: `python3 -I drop/tools/check_trace_test.py` prints CHECK_TRACE_TEST_OK.

Regression (2026-11-23, routes.sh check 5): a live result's "result arrives → settled" ran on to the next "ev" mark.
Live, the next query's keys go through the panel with no mark, so the measure took in the next query's height and
read 3423 ms for a result that settled in 158 ms.
"""
import json, os, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))


def frame(t, s, h, fade=1.0):
    return {"t": t, "s": s, "w": 640, "h": h, "ink": 1, "content": 1, "caret": True, "visible": True, "thread": "off",
            "thread_alpha": 0, "row0_dy": 0, "row0_alpha": 1, "rows": 1, "fade": fade}


def run(lines):
    with tempfile.NamedTemporaryFile("w", suffix=".jsonl", delete=False) as f:
        for l in lines:
            f.write(json.dumps(l) + "\n")
    out = subprocess.run([sys.executable, "-I", os.path.join(HERE, "check_trace.py"), f.name], capture_output=True, text=True).stdout
    os.unlink(f.name)
    return out


lines = [{"t": 0, "warm": "done"}]
t = 1000.0
while t < 1100:
    lines.append(frame(t, 8, 158)); t += 16
# The result: height grows to 496 and is still by +150 ms.
for i in range(10):
    lines.append(frame(t, 9, 158 + (496 - 158) * min(1, (i + 1) / 9), min(1, (i + 1) / 7))); t += 16
for _ in range(10):
    lines.append(frame(t, 9, 496)); t += 16
# The owner types the next query (panel keys: no "ev" mark): S3, the height moves again for a while.
for i in range(60):
    lines.append(frame(t, 3, 496 - i * 5)); t += 16
out = run(lines)
res = [l for l in out.splitlines() if "result arrives" in l]
ok = len(res) == 1 and res[0].startswith("PASS")
if not ok:
    print(out)
    print("CHECK_TRACE_TEST_FAIL")
    sys.exit(1)
print(res[0])
print("CHECK_TRACE_TEST_OK")
