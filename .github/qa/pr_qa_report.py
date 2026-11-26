#!/usr/bin/env python3
"""Read the model's verdict as data and write the QA shard's two known report files."""

import argparse
import json
import re
from pathlib import Path


RESULTS = {"pass", "fail", "blocked", "not run"}
FENCED_JSON = re.compile(r"^[ \t]*```(?:json)?[ \t]*\r?\n(.*?)^[ \t]*```[ \t]*\r?$",
                         re.IGNORECASE | re.MULTILINE | re.DOTALL)


def last_result(events):
    final = None
    for line in events:
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(event, dict) and event.get("type") == "result":
            final = event
    if not final or final.get("is_error") or not isinstance(final.get("result"), str):
        raise ValueError("the QA agent did not return a successful result")
    return final["result"]


def verdict(text, assigned):
    blocks = FENCED_JSON.findall(text)
    data = json.loads(blocks[-1] if blocks else text)
    if not isinstance(data, dict) or not isinstance(data.get("checks"), list):
        raise ValueError("the QA result must contain a checks list")
    checks = {}
    for item in data["checks"]:
        if not isinstance(item, dict) or type(item.get("n")) is not int:
            raise ValueError("a QA result has no check number")
        number = item["n"]
        if number not in assigned or number in checks:
            raise ValueError(f"the QA result repeats or was not assigned check {number}")
        status = item.get("result")
        if not isinstance(status, str) or status not in RESULTS:
            raise ValueError(f"check {number} has an invalid result")
        row = {"n": number, "result": status}
        for field in ("note", "url", "shot"):
            value = item.get(field)
            if isinstance(value, str) and value.strip():
                row[field] = value.strip()[:2000]
        if status != "pass" and not row.get("note"):
            raise ValueError(f"check {number} needs a note explaining {status}")
        checks[number] = row
    missing = set(assigned) - checks.keys()
    if missing:
        raise ValueError(f"the QA result omitted checks {', '.join(map(str, sorted(missing)))}")
    return {"pass": all(check["result"] != "fail" for check in checks.values()),
            "checks": [checks[number] for number in assigned]}


def save(events, assigned, directory):
    with events.open(encoding="utf-8") as stream:
        result = verdict(last_result(stream), assigned)
    (directory / "qa-verdict.json").write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    lines = []
    for check in result["checks"]:
        note = " ".join(check.get("note", "").split())
        suffix = f" — {note}" if note else ""
        lines.append(f"- Check {check['n']} — {check['result']}{suffix}")
    first = next((check["n"] for check in result["checks"] if check["result"] != "pass"), None)
    lines.extend(["", f"Review check {first} first." if first is not None else "Nothing to look at."])
    (directory / "qa-report.md").write_text("\n".join(lines) + "\n", encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("events", type=Path)
    parser.add_argument("checks", help="comma-separated numbers assigned to this shard")
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    try:
        save(args.events, [int(number) for number in args.checks.split(",")], args.directory)
    except (ValueError, OSError) as error:
        parser.exit(1, f"QA report: {error}\n")


if __name__ == "__main__":
    main()
