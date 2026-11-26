"""Bind the PR skill descriptions and cache key to the merge commit from GitHub."""

import base64
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

from pr_guest import SKILL_DESCRIPTION
from skill_trigger import inputs_key


def git(repo, *args, env=None):
    return subprocess.run(["git", "-C", str(repo), *args], env=env, check=True,
                          capture_output=True, timeout=90).stdout


def fetch_merge_tree(repo, repository, sha, token):
    if (not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*/[a-zA-Z0-9][a-zA-Z0-9_.-]*", repository)
            or not re.fullmatch(r"[a-f0-9]{40}", sha) or not token):
        raise ValueError("the GitHub merge commit and read token are required")
    clean = {"PATH": os.environ["PATH"], "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull,
             "GIT_TERMINAL_PROMPT": "0"}
    git(repo, "init", "--quiet", "--bare", "--template=", env=clean)
    auth = base64.b64encode(f"x-access-token:{token}".encode()).decode()
    git(repo, "fetch", "--no-tags", "--no-recurse-submodules", "--depth=1", "--filter=blob:none",
        f"https://github.com/{repository}.git", sha,
        env={**clean, "GIT_CONFIG_COUNT": "1", "GIT_CONFIG_KEY_0": "http.https://github.com/.extraheader",
             "GIT_CONFIG_VALUE_0": f"Authorization: Basic {auth}"})
    if git(repo, "rev-parse", "FETCH_HEAD", env=clean).decode().strip() != sha:
        raise ValueError("GitHub returned a different merge commit")
    git(repo, "update-ref", "--no-deref", "HEAD", sha, env=clean)


def verified_key(repo, skills, claimed):
    key = inputs_key(repo)
    if claimed != key:
        raise ValueError("the build's skill key differs from the GitHub merge commit")

    expected = {}
    for entry in git(repo, "ls-tree", "-rz", "HEAD", "--", "skills").split(b"\0"):
        if not entry:
            continue
        header, path = entry.split(b"\t", 1)
        match = SKILL_DESCRIPTION.fullmatch(path.decode("utf-8", errors="replace"))
        if match:
            mode, kind, object_id = header.split()
            if kind != b"blob" or mode not in (b"100644", b"100755"):
                raise ValueError("GitHub must hold skill descriptions as regular files")
            expected[match[1]] = object_id
    if not expected or {folder.name for folder in skills.iterdir()} != set(expected):
        raise ValueError("the skill archive contains a different set of descriptions than GitHub")
    for name, object_id in expected.items():
        description = skills / name / "SKILL.md"
        if description.parent.is_symlink() or description.is_symlink() or not description.is_file():
            raise ValueError("the staged skill descriptions must be regular files")
        if git(repo, "hash-object", "--no-filters", str(description)).strip() != object_id:
            raise ValueError("a skill description in the archive differs from GitHub")
    return key


def main():
    try:
        skills = Path(sys.argv[1]).resolve(strict=True)
        with tempfile.TemporaryDirectory() as checkout:
            repository = Path(checkout)
            fetch_merge_tree(repository, os.getenv("GITHUB_REPOSITORY", ""), os.getenv("GITHUB_SHA", ""), os.getenv("GH_TOKEN", ""))
            print(verified_key(repository, skills, os.getenv("KEY", "")))
    except subprocess.SubprocessError:
        raise SystemExit("could not verify skill inputs against GitHub") from None
    except (OSError, RuntimeError, ValueError) as error:
        raise SystemExit(f"could not verify skill inputs: {error}") from None


if __name__ == "__main__":
    main()
