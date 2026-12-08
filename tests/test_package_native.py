import base64
import json
import os
import shutil
from pathlib import Path
import sys
import tarfile
import tempfile
import tomllib
import unittest
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from native_sbom import native_sbom
from package_native import ROOT, TARGETS, digest, package, write_archive
from stage_native_release import stage
from check_release_tag import check_tag


class NativeArchiveTest(unittest.TestCase):
    def test_rebuilt_binary_cannot_be_published_with_an_older_sbom(self):
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / "mailserver"
            binary.write_bytes(b"first build")
            output = Path(tmp) / "packages"

            def rebuild(archive, sources, windows):
                binary.write_bytes(b"replacement build")
                write_archive(archive, sources, windows)

            with patch("package_native.subprocess.check_output", return_value="Blueberry Mail 0.1.0"), \
                 patch("package_native.write_archive", side_effect=rebuild):
                with self.assertRaisesRegex(ValueError, "Archive verification failed for mailserver"):
                    package(binary, "aarch64-apple-darwin", output)
            self.assertEqual(list(output.iterdir()), [])

    def test_release_tag_must_still_resolve_to_tested_commit(self):
        base = "repos/example/project/git"
        ref = base + "/ref/tags/v1"
        objects = {ref: {"object": {"type": "commit", "sha": "tested"}}}
        check_tag("example/project", "v1", "tested", objects.__getitem__)
        objects[ref] = {"object": {"type": "tag", "sha": "annotation"}}
        objects[base + "/tags/annotation"] = {"object": {"type": "commit", "sha": "tested"}}
        check_tag("example/project", "v1", "tested", objects.__getitem__)
        with self.assertRaisesRegex(ValueError, "tested commit"):
            check_tag("example/project", "v1", "other", objects.__getitem__)

    def test_inventory_preserves_locked_versions_and_binary_identity(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "Cargo.lock").write_text(
                '[[package]]\nname="local"\nversion="1"\n'
                + "".join('[[package]]\nname="dep"\nversion="' + version
                          + '"\nsource="registry+https://github.com/rust-lang/crates.io-index"\n'
                          + 'checksum="' + "a" * 64 + '"\n' for version in ("1", "2")))
            (root / "frontend").mkdir()
            lock = root / "frontend/package-lock.json"
            package = {"version": "3", "integrity": "sha512-" + base64.b64encode(bytes(64)).decode()}
            entries = {"": {}, "node_modules/@vendor/lib": package,
                       "node_modules/tool/node_modules/@vendor/lib": dict(package)}
            lock.write_text(json.dumps({"packages": entries}))
            bom = native_sbom(root, "1.2.3", "native-target", "b" * 64)
            self.assertEqual([item["purl"] for item in bom["components"]],
                             ["pkg:cargo/dep@1", "pkg:cargo/dep@2", "pkg:npm/%40vendor/lib@3"])
            self.assertEqual(bom["components"][-1]["hashes"][0]["content"], "00" * 64)
            self.assertEqual(bom["metadata"]["component"]["hashes"][0]["content"], "b" * 64)
            package["integrity"] = "sha512-" + base64.b64encode(bytes(range(64))).decode()
            lock.write_text(json.dumps({"packages": entries}))
            with self.assertRaisesRegex(ValueError, "Conflicting package checksums"):
                native_sbom(root, "1.2.3", "native-target", "b" * 64)

    def test_stage_requires_every_tagged_package_and_verifies_the_sidecar(self):
        with (ROOT / "Cargo.toml").open("rb") as source:
            version = tomllib.load(source)["workspace"]["package"]["version"]
        tag = "v" + version
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "release"
            with self.assertRaisesRegex(ValueError, "Expected release tag"):
                stage(root, output, "branch")
            with self.assertRaises(FileNotFoundError):
                stage(root, output, tag)
            documents = {name: ROOT / name for name in ("README.md", "LICENSE")}
            for target in sorted(TARGETS):
                folder = root / ("rmail-" + target)
                folder.mkdir()
                windows = target.endswith("windows-msvc")
                binary = folder / ("mailserver.exe" if windows else "mailserver")
                binary.write_bytes(target.encode())
                stem = f"rmail-{version}-{target}"
                bom = folder / (stem + ".cdx.json")
                original = json.dumps(native_sbom(ROOT, version, target, digest(binary))).encode()
                bom.write_bytes(original)
                archive = folder / (stem + (".zip" if windows else ".tar.gz"))
                write_archive(archive, {binary.name: binary, "sbom.cdx.json": bom, **documents}, windows)
                checksum = folder / (archive.name + ".sha256")
                valid = f"{digest(archive)}  {archive.name}\n".encode()
                checksum.write_bytes(valid)
            checksum.write_bytes(b"incorrect")
            with self.assertRaisesRegex(ValueError, "Archive checksum mismatch"):
                stage(root, output, tag)
            checksum.write_bytes(valid)
            bom.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "Standalone SBOM"):
                stage(root, output, tag)
            self.assertFalse(output.exists())
            bom.write_bytes(original)
            incomplete = json.loads(original)
            incomplete["components"].pop()
            bom.write_bytes(json.dumps(incomplete).encode())
            write_archive(archive, {binary.name: binary, "sbom.cdx.json": bom, **documents}, windows)
            checksum.write_bytes(f"{digest(archive)}  {archive.name}\n".encode())
            with self.assertRaisesRegex(ValueError, "Executable or SBOM identity mismatch"):
                stage(root, output, tag)
            self.assertFalse(output.exists())
            bom.write_bytes(original)
            binary.write_bytes(b"wrong executable")
            write_archive(archive, {binary.name: binary, "sbom.cdx.json": bom, **documents}, windows)
            checksum.write_bytes(f"{digest(archive)}  {archive.name}\n".encode())
            with self.assertRaisesRegex(ValueError, "Executable or SBOM identity mismatch"):
                stage(root, output, tag)
            self.assertFalse(output.exists())
            binary.write_bytes(target.encode())
            write_archive(archive, {binary.name: binary, "sbom.cdx.json": bom, **documents}, windows)
            checksum.write_bytes(valid)
            write_archive(archive, {binary.name: binary, "sbom.cdx.json": bom}, windows)
            checksum.write_bytes(f"{digest(archive)}  {archive.name}\n".encode())
            with self.assertRaisesRegex(ValueError, "Unexpected archive contents"):
                stage(root, output, tag)
            self.assertFalse(output.exists())
            write_archive(archive, {binary.name: binary, "sbom.cdx.json": bom, **documents}, windows)
            checksum.write_bytes(valid)
            copy = shutil.copyfile

            def incomplete_copy(source, destination):
                if source == archive:
                    destination.write_bytes(b"incomplete archive")
                else:
                    copy(source, destination)

            with patch("stage_native_release.shutil.copyfile", side_effect=incomplete_copy):
                with self.assertRaisesRegex(ValueError, "Archive checksum mismatch"):
                    stage(root, output, tag)
            self.assertFalse(output.exists())
            stage(root, output, tag)
            lines = (output / "SHA256SUMS").read_text().splitlines()
            self.assertEqual(len(lines), len(TARGETS) * 2 + 1)
            compose = (output / "compose.yaml").read_text()
            self.assertNotIn("    build:", compose)
            self.assertIn(f'${{RMAIL_IMAGE:-ghcr.io/woodgh/rmail:{version}}}', compose)
            for line in lines:
                checksum, name = line.split("  ")
                self.assertEqual(checksum, digest(output / name))

    def test_archives_preserve_bytes_and_ignore_build_host_metadata(self):
        for windows in (False, True):
            with self.subTest(windows=windows), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                name = "mailserver.exe" if windows else "mailserver"
                source = root / name
                content = b"fixture\0\xff"
                source.write_bytes(content)
                archive = root / "bundle"
                write_archive(archive, {name: source}, windows)
                first = digest(archive)
                os.utime(source, (1700000000, 1700000000))
                write_archive(archive, {name: source}, windows)
                self.assertEqual(digest(archive), first)
                if windows:
                    with zipfile.ZipFile(archive) as bundle:
                        self.assertEqual(bundle.read(name), content)
                else:
                    with tarfile.open(archive) as bundle:
                        entry = bundle.getmember(name)
                        self.assertEqual(entry.mode, 0o755)
                        self.assertEqual((entry.uname, entry.gname), ("", ""))
                        with bundle.extractfile(entry) as file:
                            self.assertEqual(file.read(), content)


if __name__ == "__main__":
    unittest.main()
