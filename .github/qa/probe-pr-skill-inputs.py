"""Exercise the trusted skill check with the read-only GitHub Actions job token."""

import os
import shutil
import tempfile
from pathlib import Path

import skill_trigger
from pr_skill_inputs import fetch_merge_tree, verified_key


TARGET = "6ea929f0b4d2671a3350d99d88ff7747bd83e463"
ROOT = Path(__file__).resolve().parents[2]

with tempfile.TemporaryDirectory() as name:
    root = Path(name)
    checkout = root / "git"
    checkout.mkdir()
    fetch_merge_tree(checkout, os.environ["GITHUB_REPOSITORY"], TARGET, os.environ["PROOF_GITHUB_TOKEN"])
    # The diagnostic branch predates the reusable workflow. Reuse the production key inputs for the real merge tree.
    skill_trigger.INPUTS += (".github/workflows/pr-oauth-qa.yml",)
    os.environ["AGENT_AUTH"] = "chatgpt"
    key = skill_trigger.inputs_key(checkout)
    skills = root / "skills"
    for description in (ROOT / "skills").glob("*/SKILL.md"):
        stage = skills / description.parent.name
        stage.mkdir(parents=True)
        shutil.copyfile(description, stage / description.name)
    assert verified_key(checkout, skills, key) == key
    path = next(skills.glob("*/SKILL.md"))
    path.write_bytes(path.read_bytes() + b"\nControlled fixture change.\n")
    try:
        verified_key(checkout, skills, key)
    except ValueError as error:
        assert str(error) == "a skill description in the archive differs from GitHub"
    else:
        raise AssertionError("the changed description was accepted")
    print("SKILL_INPUT_PROVENANCE_OK real private merge tree fetched, exact staged descriptions matched, changed description refused")
