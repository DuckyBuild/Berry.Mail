"""Collect the tested CI packages for a version-tagged draft release."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import tarfile
import tempfile
import tomllib
import zipfile

from native_sbom import native_sbom
from package_native import ROOT, TARGETS, digest


def write_release_compose(compose, repository, version):
    template = (ROOT / "compose.yaml").read_text(encoding="utf-8")
    build = "    build: .\n"
    if template.count(build) != 1:
        raise ValueError("Expected one source build in compose.yaml")
    image = f"ghcr.io/{repository.lower()}:{version}"
    compose.write_bytes(template.replace(build, f'    image: "${{RMAIL_IMAGE:-{image}}}"\n').encode())


def stage(artifacts, output, tag, repository="woodgh/rmail"):
    with (ROOT / "Cargo.toml").open("rb") as source:
        version = tomllib.load(source)["workspace"]["package"]["version"]
    if tag != "v" + version:
        raise ValueError(f"Expected release tag v{version}")
    if output.exists():
        raise FileExistsError(output)
    with tempfile.TemporaryDirectory(dir=output.parent) as temporary:
        assets = Path(temporary) / "assets"
        assets.mkdir()
        lines = []
        for target in sorted(TARGETS):
            folder = artifacts / f"berry-{target}"
            stem = f"berry-{version}-{target}"
            windows = target.endswith("windows-msvc")
            archive = assets / (stem + (".zip" if windows else ".tar.gz"))
            bom = assets / (stem + ".cdx.json")
            checksum = folder / (archive.name + ".sha256")
            for path in (archive, bom):
                shutil.copyfile(folder / path.name, path)
            line = f"{digest(archive)}  {archive.name}\n"
            if checksum.read_bytes() != line.encode("ascii"):
                raise ValueError(f"Archive checksum mismatch for {target}")
            executable = "mailserver.exe" if windows else "mailserver"
            expected_files = sorted([executable, "LICENSE", "README.md", "sbom.cdx.json"])
            if windows:
                with zipfile.ZipFile(archive) as bundle:
                    if sorted(bundle.namelist()) != expected_files:
                        raise ValueError(f"Unexpected archive contents for {target}")
                    embedded = bundle.read("sbom.cdx.json")
                    with bundle.open("mailserver.exe") as binary:
                        binary_hash = hashlib.file_digest(binary, "sha256").hexdigest()
            else:
                with tarfile.open(archive, "r:gz") as bundle:
                    if sorted(bundle.getnames()) != expected_files or not all(
                        member.isfile() for member in bundle.getmembers()
                    ):
                        raise ValueError(f"Unexpected archive contents for {target}")
                    if bundle.getmember(executable).mode != 0o755:
                        raise ValueError(f"Incorrect executable permissions for {target}")
                    with bundle.extractfile("sbom.cdx.json") as source:
                        embedded = source.read()
                    with bundle.extractfile("mailserver") as binary:
                        binary_hash = hashlib.file_digest(binary, "sha256").hexdigest()
            if embedded != bom.read_bytes():
                raise ValueError(f"Standalone SBOM differs from archive for {target}")
            expected = native_sbom(ROOT, version, target, binary_hash)
            if json.loads(embedded) != expected:
                raise ValueError(f"Executable or SBOM identity mismatch for {target}")
            lines.extend([line, f"{digest(bom)}  {bom.name}\n"])
        compose = assets / "compose.yaml"
        write_release_compose(compose, repository, version)
        lines.append(f"{digest(compose)}  compose.yaml\n")
        (assets / "SHA256SUMS").write_bytes("".join(lines).encode("ascii"))
        assets.rename(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("artifacts", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--repository", default="woodgh/rmail")
    args = parser.parse_args()
    stage(args.artifacts, args.output, args.tag, args.repository)
