"""Bundle a tested native release and verify the executable from the resulting archive."""
import argparse
import gzip
import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile


from native_sbom import native_sbom


ROOT = Path(__file__).resolve().parents[1]
TARGETS = {"aarch64-apple-darwin", "aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"}


def digest(path):
    checksum = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(chunk)
    return checksum.hexdigest()


def write_archive(archive, sources, windows):
    """Keep build-user names and source filesystem timestamps out of release archives."""
    if windows:
        with zipfile.ZipFile(archive, "w") as bundle:
            for name, path in sources.items():
                entry = zipfile.ZipInfo(name)
                entry.compress_type = zipfile.ZIP_DEFLATED
                entry.create_system = 0
                with path.open("rb") as src, bundle.open(entry, "w") as dst:
                    shutil.copyfileobj(src, dst)
    else:
        with archive.open("wb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0) as gz:
            with tarfile.open(fileobj=gz, mode="w") as bundle:
                for name, path in sources.items():
                    entry = tarfile.TarInfo(name)
                    entry.size = path.stat().st_size
                    entry.mode = 0o755 if name == "mailserver" else 0o644
                    with path.open("rb") as src:
                        bundle.addfile(entry, src)


def package(binary, target, output, delivery_report=None):
    version = subprocess.check_output([str(binary), "version"], text=True).strip()
    match = re.fullmatch(r"Blueberry Mail ([0-9]+\.[0-9]+\.[0-9]+(?:[-+][0-9A-Za-z.+-]+)?)", version)
    if not match:
        raise ValueError(f"Unexpected mailserver version: {version!r}")
    windows = target.endswith("windows-msvc")
    name = "mailserver.exe" if windows else "mailserver"
    sources = {name: binary, "LICENSE": ROOT / "LICENSE", "README.md": ROOT / "README.md"}
    archive_name = f"rmail-{match[1]}-{target}" + (".zip" if windows else ".tar.gz")
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as temporary:
        work = Path(temporary)
        archive = work / archive_name
        unpacked = work / "unpacked"
        unpacked.mkdir()
        bom = work / f"rmail-{match[1]}-{target}.cdx.json"
        binary_hash = digest(binary)
        inventory = native_sbom(ROOT, match[1], target, binary_hash)
        bom.write_bytes((json.dumps(inventory, indent=2) + "\n").encode("utf-8"))
        sources["sbom.cdx.json"] = bom
        write_archive(archive, sources, windows)
        if windows:
            with zipfile.ZipFile(archive) as bundle:
                bundle.extractall(unpacked)
        else:
            # This archive contains only the local files added above.
            with tarfile.open(archive, "r:gz") as bundle:
                for filename in sources:
                    item = bundle.getmember(filename)
                    with bundle.extractfile(item) as src, (unpacked / filename).open("wb") as dst:
                        shutil.copyfileobj(src, dst)
                    (unpacked / filename).chmod(item.mode)
        for filename, path in sources.items():
            expected = binary_hash if filename == name else digest(path)
            if digest(unpacked / filename) != expected:
                raise ValueError(f"Archive verification failed for {filename}")
        installed = subprocess.check_output([str(unpacked / name), "version"], cwd=unpacked, text=True)
        if installed.strip() != version:
            raise ValueError("Packaged executable version mismatch")
        report = subprocess.check_output(
            [sys.executable, str(ROOT / "benchmarks/idle_memory.py"), "--local-setup", str(unpacked / name)],
            cwd=unpacked,
        )
        if delivery_report is not None:
            delivery_report.parent.mkdir(parents=True, exist_ok=True)
            delivery_report.write_bytes(report)
        checksum = work / (archive_name + ".sha256")
        checksum.write_bytes(f"{digest(archive)}  {archive_name}\n".encode("ascii"))
        os.replace(bom, output / bom.name)
        os.replace(archive, output / archive.name)
        os.replace(checksum, output / checksum.name)
    print(f"Verified {version} in {archive_name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=sorted(TARGETS))
    parser.add_argument("--output", type=Path, default=ROOT / "target" / "packages")
    parser.add_argument("--delivery-report", type=Path, help="Save the packaged server first-delivery measurement")
    args = parser.parse_args()
    host = subprocess.check_output(["rustc", "--print", "host-tuple"], text=True).strip()
    # Cargo puts explicit cross-target builds beneath their target triple.
    artifacts = ROOT / "target" if args.target == host else ROOT / "target" / args.target
    name = "mailserver.exe" if args.target.endswith("windows-msvc") else "mailserver"
    binary = artifacts / "release" / name
    package(binary.resolve(strict=True), args.target, args.output.resolve(), args.delivery_report)
