import importlib.util
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).parents[1] / "artifact-hashes.py"
spec = importlib.util.spec_from_file_location("artifact_hashes", SCRIPT)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class PublishedArtifactsTest(unittest.TestCase):
    def test_published_sdk_bytes_match_build_artifacts(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            built = root / "built"
            published = root / "published"
            built.mkdir()
            published.mkdir()
            files = {
                "unbrowse-13.20.0.tgz": b"top-level npm package",
                "unbrowse-linux-x64-13.20.0.tgz": b"platform package",
                "unbrowse-13.20.0-py3-none-any.whl": b"portable wheel",
            }
            for name, contents in files.items():
                (built / name).write_bytes(contents)
                (published / name).write_bytes(contents)
            expected = module.artifact_hashes(built)
            module.verify(published, __import__("json").dumps(expected))
            (published / "unbrowse-linux-x64-13.20.0.tgz").write_bytes(b"changed after the build")
            with self.assertRaisesRegex(ValueError, "changed"):
                module.verify(published, __import__("json").dumps(expected))

    def test_platform_build_hashes_match_after_sdk_packaging(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            build = root / "platform-build"
            packages = root / "sdk-packages"
            build.mkdir()
            packages.mkdir()
            platform_name = "unbrowse-linux-x64-13.20.0.tgz"
            (build / platform_name).write_bytes(b"platform package from build job")
            (packages / platform_name).write_bytes(b"platform package from build job")
            (packages / "unbrowse-13.20.0.tgz").write_bytes(b"sdk package")
            module.verify(packages, __import__("json").dumps(module.artifact_hashes(build)), allow_extra=True)
            (packages / platform_name).write_bytes(b"repacked platform package")
            with self.assertRaisesRegex(ValueError, "changed"):
                module.verify(packages, __import__("json").dumps(module.artifact_hashes(build)), allow_extra=True)

    def test_untrusted_build_tools_cannot_change_signed_targets(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            built = root / "signed-build"
            built.mkdir()
            package = built / "unbrowse-linux-x64-13.20.0.tgz"
            package.write_bytes(b"package whose integrity is named by signed targets")
            expected = module.artifact_hashes(built)
            package.write_bytes(b"modified by an untrusted packaging tool")
            with self.assertRaisesRegex(ValueError, "changed"):
                module.verify(built, __import__("json").dumps(expected))

    def test_published_artifact_set_must_match_build_output(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            root.mkdir(exist_ok=True)
            (root / "unbrowse-13.20.0.tgz").write_bytes(b"built")
            expected = module.artifact_hashes(root)
            (root / "unbrowse-extra-13.20.0.whl").write_bytes(b"unlisted")
            with self.assertRaisesRegex(ValueError, "extra"):
                module.verify(root, __import__("json").dumps(expected))


if __name__ == "__main__":
    unittest.main()
