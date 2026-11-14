#!/usr/bin/env python3
"""Puts the time each line of the user agent's record arrived in front of it: {"t": seconds since the first, "e":
the line as it came}. The record has no clock of its own, and how long a person's agent waits is part of the reading."""
import json, sys, time

start = None
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    now = time.time()
    start = start or now
    try:
        event = json.loads(line)
    except ValueError:
        event = {'type': 'text', 'text': line}
    sys.stdout.write(json.dumps({'t': round(now - start, 1), 'e': event}) + '\n')
    sys.stdout.flush()
