"""A wheel that carries the node's programs runs only where they were built, so it says so in its tag. Without them it
is the client alone, for any Python 3."""

from pathlib import Path

from hatchling.builders.hooks.plugin.interface import BuildHookInterface

# The programs are built on Apple silicon Macs (the release's macOS job).
TAG = "py3-none-macosx_11_0_arm64"


class CustomBuildHook(BuildHookInterface):
    def initialize(self, version, build_data):
        if self.target_name != "wheel":
            return
        if (Path(self.root) / "src" / "unbrowse" / "bin" / "unbrowse-node").exists():
            build_data["pure_python"] = False
            build_data["tag"] = TAG
