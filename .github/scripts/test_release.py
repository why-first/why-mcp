"""Credential-free release integrity tests; never tag or publish a real repository."""

import importlib.util
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
from pathlib import Path
from types import ModuleType
from typing import TYPE_CHECKING, cast

if TYPE_CHECKING:
    from collections.abc import Callable

SCRIPTS = Path(__file__).resolve().parent
ROOT = SCRIPTS.parents[1]
TARGETS = ("aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl")


def load(name: str) -> ModuleType:
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / f"{name}.py")
    if spec is None or spec.loader is None:
        raise ImportError(f"Cannot load {name}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def parse(text: str) -> dict[str, object]:
    return cast("dict[str, object]", tomllib.loads(text))


def table(value: object) -> dict[str, object]:
    return cast("dict[str, object]", value)


def entries(value: object) -> list[dict[str, object]]:
    return [table(entry) for entry in cast("list[object]", value)]


set_version = cast("Callable[[str, Path], None]", load("set-release-version").set_version)


class ReleaseTests(unittest.TestCase):
    def test_package_metadata_matches_lockfile(self) -> None:
        package = table(parse((ROOT / "Cargo.toml").read_text())["package"])
        self.assertEqual(package["name"], "why-mcp")
        packages = entries(parse((ROOT / "Cargo.lock").read_text())["package"])
        locked = [entry for entry in packages if entry["name"] == "why-mcp" and "source" not in entry]
        self.assertEqual(len(locked), 1)
        self.assertEqual(locked[0]["version"], package["version"])

    @unittest.skipUnless(os.name == "posix", "Native release targets are Unix")
    # @verifies REQ-0018: archives are named by version and target and hold one same-named directory
    # with the executable, README, license, example configuration and review skill.
    def test_packager_produces_the_archive_contract(self) -> None:
        for target in TARGETS:
            with self.subTest(target=target), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                for filename in ("README.md", "LICENSE", "why.example.yaml"):
                    _ = shutil.copy2(ROOT / filename, root / filename)
                _ = shutil.copytree(ROOT / "skills", root / "skills")
                binary = root / f"target/{target}/release/why-mcp"
                binary.parent.mkdir(parents=True)
                _ = binary.write_bytes(b"fixture executable")
                binary.chmod(0o755)
                env = dict(os.environ, RELEASE_TAG="v0.1.0", BUILD_TARGET=target)
                _ = subprocess.run([sys.executable, str(SCRIPTS / "package-release.py")], cwd=root, env=env, check=True)
                name = f"why-mcp-v0.1.0-{target}"
                self.assertEqual([path.name for path in (root / "dist").iterdir()], [f"{name}.tar.gz"])
                with tarfile.open(root / "dist" / f"{name}.tar.gz", "r:gz") as archive:
                    files = {member.name: member for member in archive.getmembers() if member.isfile()}
                    skills = {
                        f"{name}/skills/{path.relative_to(ROOT / 'skills')}" for path in (ROOT / "skills").rglob("*") if path.is_file()
                    }
                    self.assertEqual(
                        set(files), {f"{name}/{file}" for file in ("why-mcp", "README.md", "LICENSE", "why.example.yaml")} | skills
                    )
                    self.assertTrue(files[f"{name}/why-mcp"].mode & 0o111)
                    extracted = archive.extractfile(files[f"{name}/why-mcp"])
                    if extracted is None:
                        self.fail("The executable is not a regular file in the archive")
                    self.assertEqual(extracted.read(), b"fixture executable")

    def test_publish_requires_verified_candidates_before_publication(self) -> None:
        release = (ROOT / ".github/workflows/release.yml").read_text()
        publisher = release.split("  publish:\n", 1)[1]
        self.assertIn("needs: [plan, release-readiness, release-candidate]", publisher)
        self.assertIn("persist-credentials: false", publisher)
        order = ["actions/release/evidence@", "operation: verify", "sha256sum", "actions/release/publish-release@"]
        self.assertEqual([publisher.index(step) for step in order], sorted(publisher.index(step) for step in order))

    def test_only_root_version_changes_and_invalid_versions_leave_files_untouched(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = '[package]\nname = "why-mcp"\nversion = "0.1.0"\n\n[dependencies]\nserde = "1"\n'
            dependency = '\n[[package]]\nname = "serde"\nversion = "1.2.3"\nsource = "registry+example"\n'
            lock = 'version = 4\n\n[[package]]\nname = "why-mcp"\nversion = "0.1.0"\n' + dependency
            _ = (root / "Cargo.toml").write_text(manifest)
            _ = (root / "Cargo.lock").write_text(lock)
            for invalid in ("v1.0.0", "1.0.0;echo bad", "01.2.3", "1.0.0-beta.1"):
                with self.assertRaises(ValueError):
                    set_version(invalid, root)
                self.assertEqual((root / "Cargo.toml").read_text(), manifest)
            set_version("2.3.4", root)
            self.assertEqual(table(parse((root / "Cargo.toml").read_text())["package"])["version"], "2.3.4")
            self.assertTrue((root / "Cargo.lock").read_text().endswith(dependency))

    # @verifies REQ-0017: the release matrix builds a native executable for each target that the requirement lists.
    def test_native_matrix_and_archive_contract_cover_the_same_platforms(self) -> None:
        documented = re.findall(r"\(`([a-z0-9_-]+)`\)", (ROOT / "why/requirements/REQ-0017.yaml").read_text())
        self.assertEqual(set(documented), set(TARGETS))
        workflow = (ROOT / ".github/workflows/release.yml").read_text()
        release: list[tuple[str, str]] = re.findall(r"- \{os: ([^,]+), target: ([^}]+)\}", workflow)
        self.assertEqual({target for _, target in release}, set(TARGETS))
        self.assertEqual(len(release), len(TARGETS))

    def test_release_job_contract_and_tasks(self) -> None:
        workflow = (ROOT / ".github/workflows/release.yml").read_text()
        parts: list[str] = re.split(r"^  ([a-z-]+):\n", workflow.split("jobs:\n", 1)[1], flags=re.MULTILINE)
        jobs = dict(zip(parts[1::2], parts[2::2], strict=True))
        self.assertEqual(set(jobs), {"plan", "release-readiness", "release-candidate", "publish"})
        candidate = jobs["release-candidate"]
        ordered = ["mise run build --offline", "actions/release/governance@", "mise run package", "actions/release/evidence@"]
        self.assertEqual([candidate.index(step) for step in ordered], sorted(candidate.index(step) for step in ordered))
        self.assertIn("context: ${{ matrix.target }}", candidate)
        tasks = table(parse((ROOT / "mise.toml").read_text())["tasks"])
        self.assertEqual(table(tasks["build"])["run"], "cargo build --release --locked")
        self.assertEqual(table(tasks["package"])["run"], "python3 .github/scripts/package-release.py")
        self.assertIn("group: release-main", workflow)
        self.assertFalse((ROOT / "release.config.mjs").exists())


if __name__ == "__main__":
    _ = unittest.main()
