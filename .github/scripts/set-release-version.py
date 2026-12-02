"""Set only the root crate's version, without dependency resolution or publication."""

import re
import sys
import tomllib
from pathlib import Path
from typing import cast

CURRENT_DIRECTORY = Path()


def table(value: object) -> dict[str, object]:
    return cast("dict[str, object]", value)


def packages(text: str) -> list[dict[str, object]]:
    return [table(entry) for entry in cast("list[object]", table(tomllib.loads(text))["package"])]


def set_version(version: str, root: Path | None = None) -> None:
    if not re.fullmatch(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", version, re.ASCII):
        raise ValueError("Expected a stable semantic version x.y.z")
    root = root or CURRENT_DIRECTORY
    manifest = root / "Cargo.toml"
    lock = root / "Cargo.lock"
    original_manifest, original_lock = manifest.read_text(), lock.read_text()
    package = table(table(tomllib.loads(original_manifest))["package"])
    name = str(package["name"])
    locked = [entry for entry in packages(original_lock) if entry["name"] == name and "source" not in entry]
    if len(locked) != 1 or locked[0]["version"] != package["version"]:
        raise ValueError("Root manifest/lock versions must agree")
    updated_manifest, count = re.subn(
        r'(\[package\]\s*\n(?:(?!\[).)*?^version\s*=\s*)"[^"]+"',
        lambda m: f'{m[1]}"{version}"',
        original_manifest,
        count=1,
        flags=re.MULTILINE | re.DOTALL,
    )
    pattern = r'(\[\[package\]\]\nname = "' + re.escape(name) + r'"\nversion = ")[^"]+("\n)'
    updated_lock, lock_count = re.subn(pattern, lambda m: f"{m[1]}{version}{m[2]}", original_lock)
    if count != 1 or lock_count != 1:
        raise ValueError("Expected exactly one root package version in each file")
    if table(table(tomllib.loads(updated_manifest))["package"])["version"] != version:
        raise ValueError("The updated manifest does not carry the requested version")
    _ = tomllib.loads(updated_lock)
    _ = manifest.write_text(updated_manifest)
    _ = lock.write_text(updated_lock)


if __name__ == "__main__":
    set_version(sys.argv[1])
