"""Package an already-built and smoke-tested native executable; no network operations."""

import os
import shutil
import tarfile
import tempfile
from pathlib import Path

target = os.environ["BUILD_TARGET"]
name = f"why-mcp-{os.environ['RELEASE_TAG']}-{target}"
binary = Path(f"target/{target}/release/why-mcp")
output = Path("dist")
output.mkdir(exist_ok=True)
with tempfile.TemporaryDirectory() as temporary:
    folder = Path(temporary) / name
    folder.mkdir()
    for source in (binary, Path("README.md"), Path("LICENSE"), Path("why.example.yaml")):
        _ = shutil.copy2(source, folder / source.name)
    _ = shutil.copytree("skills", folder / "skills")
    with tarfile.open(output / f"{name}.tar.gz", "w:gz") as archive:
        archive.add(folder, arcname=name)
