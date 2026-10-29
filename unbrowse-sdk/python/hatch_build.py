"""A wheel that carries Unbrowse.app runs only where it was built, so it says so in its tag. Without it the wheel is
the client alone, for any Python 3."""

from pathlib import Path

from hatchling.builders.hooks.plugin.interface import BuildHookInterface

# The app is built on Apple silicon Macs (the release's macOS job).
TAG = "py3-none-macosx_11_0_arm64"


class CustomBuildHook(BuildHookInterface):
    def initialize(self, version, build_data):
        if self.target_name != "wheel":
            return
        if (Path(self.root) / "src" / "unbrowse" / "Unbrowse.app" / "Contents" / "MacOS" / "unbrowse-node").exists():
            build_data["pure_python"] = False
            build_data["tag"] = TAG
