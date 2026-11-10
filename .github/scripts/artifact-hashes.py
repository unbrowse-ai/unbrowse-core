#!/usr/bin/env python3
"""Record and verify immutable hashes for package files crossing release jobs."""

import argparse
import hashlib
import json
from pathlib import Path
import sys


def artifact_hashes(directory: Path) -> dict[str, str]:
    files = sorted([*directory.glob("*.tgz"), *directory.glob("*.whl")])
    if not files:
        raise ValueError(f"{directory} has no package tarballs or wheels")
    if len({file.name for file in files}) != len(files):
        raise ValueError("artifact filenames must be unique")
    return {
        file.name: hashlib.sha256(file.read_bytes()).hexdigest()
        for file in files
    }


def record(directory: Path, github_output: Path) -> dict[str, str]:
    hashes = artifact_hashes(directory)
    with github_output.open("a", encoding="utf-8") as output:
        output.write(f"hashes={json.dumps(hashes, sort_keys=True, separators=(',', ':'))}\n")
    return hashes


def verify(directory: Path, expected_json: str, allow_extra: bool = False) -> None:
    expected = json.loads(expected_json)
    actual = artifact_hashes(directory)
    missing = sorted(set(expected) - set(actual))
    extra = sorted(set(actual) - set(expected))
    changed = sorted(name for name in set(expected) & set(actual) if expected[name] != actual[name])
    if missing or changed or (extra and not allow_extra):
        raise ValueError(f"artifact set/hash mismatch: missing={missing}, extra={extra}, changed={changed}")


def main() -> int:
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="command", required=True)
    recorder = sub.add_parser("record")
    recorder.add_argument("directory", type=Path)
    recorder.add_argument("--github-output", type=Path, required=True)
    checker = sub.add_parser("verify")
    checker.add_argument("directory", type=Path)
    checker.add_argument("--expected", required=True)
    subset = sub.add_parser("verify-subset")
    subset.add_argument("directory", type=Path)
    subset.add_argument("--expected", required=True)
    args = parser.parse_args()
    try:
        if args.command == "record":
            record(args.directory, args.github_output)
        else:
            verify(args.directory, args.expected, allow_extra=args.command == "verify-subset")
    except (OSError, ValueError, json.JSONDecodeError) as error:
        print(f"artifact hash check: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
