#!/usr/bin/env python3
"""Which of CI's long jobs a pull request's changed files can reach (ci.yml, job `scope`).

Reads the changed paths, one per line, on stdin (a renamed file's old path is a changed path too) and writes one
`<job>=true|false` line per long job, for $GITHUB_OUTPUT, then the reason for each on stderr.

Two kinds of job. The settlement and window jobs read a closed set of folders, each named below with what reads it,
so they run when a file in that set changed. The Rust jobs (engine, node, elsewhere) read across the repository
(the node's tests read docs/, test-banks/, the SDKs, the plugins and the telemetry schema), so a path the table
doesn't name runs all three; only a path the table says they can't read leaves them out.

Every job runs for a change to .github/, an empty list or one that was cut short (`--complete false`), and anything
but a pull request: a push to a branch, a manual run (`--event`). The short jobs are not in the table: they always
run, since each takes under a minute.

Prove a change to the table with `python3 -I .github/scripts/test/test_ci_scope.py`.
"""
import argparse
import sys

# Each long job, as ci.yml names its `if:` output.
JOBS = ("settlement", "engine", "node", "elsewhere", "window")
RUST = {"engine", "node", "elsewhere"}
ALL = set(JOBS)

# First match wins, so a deeper prefix comes before the folder it sits in. A path no prefix matches reaches RUST.
TABLE = (
    # The workflows, their scripts and their pinned tools: what every job is.
    (".github/", ALL),
    # The node embeds these artifacts and the runtime manifest; the settlement job checks they are this build's.
    ("unbrowse-node/app/contracts/", {"settlement", "node", "elsewhere"}),
    # The window's icon is the app's (unbrowse-node/window/build.zig).
    ("unbrowse-node/app/icons/", {"node", "elsewhere", "window"}),
    # The window is a zig build of its own (build.zig reads src/ and the icons above): the window job tests it, the
    # builds elsewhere build it.
    ("unbrowse-node/window/", {"window", "elsewhere"}),
    # The browser engine the node links and the browser's CLI writes its capture log with: the engine job tests it.
    ("unbrowse-node/crates/browser/", RUST),
    ("unbrowse-node/", {"node", "elsewhere"}),
    # The node builds on the browser's engine, its tests drive the browser's CLI, and the CLI embeds the dashboard.
    ("unbrowse-browser/", RUST),
    # The contracts and their spec. Forge reads no file outside this folder (foundry.toml grants no fs_permissions),
    # and no Rust or zig reads it.
    ("unbrowse-settlement/", {"settlement"}),
    # The Antithesis harness reads the contracts' ABIs, and builds the node with features of its own.
    ("antithesis/", {"settlement"} | RUST),
    # The papers are checked by a short job; nothing long reads them.
    ("papers/", set()),
)


def scope(paths, event):
    """{job: (runs, reason)} for these changed paths under this event."""
    if event != "pull_request":
        return {job: (True, f"a {event} runs every job") for job in JOBS}
    if not paths:
        return {job: (True, "no full list of changed files, so every job runs") for job in JOBS}
    reached = {job: [] for job in JOBS}
    for path in paths:
        jobs = next((jobs for prefix, jobs in TABLE if path.startswith(prefix)), RUST)
        for job in jobs:
            reached[job].append(path)
    return {
        job: (True, f"{hits[0]} reaches it" + (f" (and {len(hits) - 1} more)" if len(hits) > 1 else ""))
        if hits else (False, "no changed file reaches it")
        for job, hits in reached.items()
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--event", required=True, help="github.event_name")
    parser.add_argument("--complete", choices=("true", "false"), default="true",
                        help="false when the list of changed files may have been cut short: every job runs")
    args = parser.parse_args(argv)
    paths = [line.strip() for line in sys.stdin if line.strip()]
    if args.complete != "true":
        paths = []
    for job, (runs, why) in scope(paths, args.event).items():
        print(f"{job}={'true' if runs else 'false'}")
        print(f"{job}: {'runs' if runs else 'left out'}, {why}", file=sys.stderr)


if __name__ == "__main__":
    main()
