"""The wheel's build hook (hatch_build.py): a wheel carrying the programs is tagged for the machine they were built
for, and one without them is the client alone, for any Python 3. Run without hatchling: the hook's base class is
stood in for, so only the hook's own rule is checked."""

import importlib.util
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

from support import SRC, environment

HOOK = SRC.parent / "hatch_build.py"


def load_hook():
    """hatch_build.CustomBuildHook, over a stand-in for hatchling's BuildHookInterface."""

    class BuildHookInterface:
        def __init__(self, root, target_name):
            self.root = root
            self.target_name = target_name

    modules = {}
    for name in ("hatchling", "hatchling.builders", "hatchling.builders.hooks", "hatchling.builders.hooks.plugin", "hatchling.builders.hooks.plugin.interface"):
        modules[name] = types.ModuleType(name)
    modules["hatchling.builders.hooks.plugin.interface"].BuildHookInterface = BuildHookInterface
    with mock.patch.dict(sys.modules, modules):
        spec = importlib.util.spec_from_file_location("hatch_build", HOOK)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    return module.CustomBuildHook


class BuildHook(unittest.TestCase):
    def build(self, root, target="wheel"):
        data = {}
        load_hook()(str(root), target).initialize("standard", data)
        return data

    def test_a_wheel_without_the_programs_is_the_client_alone(self):
        with tempfile.TemporaryDirectory() as root:
            self.assertEqual(self.build(root), {})

    def test_a_wheel_with_the_programs_takes_the_tag_it_is_given(self):
        with tempfile.TemporaryDirectory() as root:
            bin_dir = Path(root, "src", "unbrowse", "bin")
            bin_dir.mkdir(parents=True)
            (bin_dir / "unbrowse-node").write_text("")
            with environment(UNBROWSE_WHEEL_TAG="py3-none-manylinux_2_35_x86_64"):
                self.assertEqual(self.build(root), {"pure_python": False, "tag": "py3-none-manylinux_2_35_x86_64"})
            with environment(UNBROWSE_WHEEL_TAG=None), self.assertRaisesRegex(RuntimeError, "UNBROWSE_WHEEL_TAG"):
                self.build(root)
            self.assertEqual(self.build(root, target="sdist"), {}, "only a wheel is tagged")

    def test_the_mac_app_counts_as_the_programs(self):
        with tempfile.TemporaryDirectory() as root:
            macos = Path(root, "src", "unbrowse", "Unbrowse.app", "Contents", "MacOS")
            macos.mkdir(parents=True)
            (macos / "unbrowse-node").write_text("")
            with environment(UNBROWSE_WHEEL_TAG="py3-none-macosx_11_0_arm64"):
                self.assertEqual(self.build(root)["tag"], "py3-none-macosx_11_0_arm64")


if __name__ == "__main__":
    unittest.main()
