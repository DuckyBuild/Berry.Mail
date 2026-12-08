"""Generate a deterministic CycloneDX inventory of the native build inputs."""
import base64
import json
import re
import tomllib
from urllib.parse import quote


def component(ecosystem, name, version, algorithm, checksum):
    purl = f"pkg:{ecosystem}/{quote(name, safe='/')}@{quote(version, safe='')}"
    if len(checksum) != {"SHA-256": 64, "SHA-512": 128}[algorithm] or not re.fullmatch("[0-9a-f]+", checksum):
        raise ValueError(f"Invalid package checksum for {purl}")
    return {"type": "library", "name": name, "version": version, "bom-ref": purl, "purl": purl,
            "hashes": [{"alg": algorithm, "content": checksum}]}


def native_sbom(root, version, target, binary_hash):
    with (root / "Cargo.lock").open("rb") as stream:
        rust = tomllib.load(stream)["package"]
    packages = {}
    for crate in rust:
        if "source" not in crate:
            continue  # Workspace source builds the primary application.
        if crate["source"] != "registry+https://github.com/rust-lang/crates.io-index":
            raise ValueError(f"Unsupported Cargo source for {crate['name']}")
        item = component("cargo", crate["name"], crate["version"], "SHA-256", crate["checksum"])
        packages[item["purl"]] = item

    lock = json.loads((root / "frontend/package-lock.json").read_text(encoding="utf-8"))
    for path, package in lock["packages"].items():
        if not path:
            continue
        name = package.get("name", path.rsplit("node_modules/", 1)[-1])
        algorithm, encoded = package["integrity"].split("-", 1)
        if algorithm != "sha512":
            raise ValueError(f"Unsupported npm integrity algorithm for {name}")
        item = component("npm", name, package["version"], "SHA-512",
                         base64.b64decode(encoded, validate=True).hex())
        previous = packages.setdefault(item["purl"], item)
        if previous != item:
            raise ValueError(f"Conflicting package checksums for {name}")
    return {
        "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
        "metadata": {"component": {
            "type": "application", "name": "Blueberry Mail", "version": version,
            "hashes": [{"alg": "SHA-256", "content": binary_hash}],
            "properties": [{"name": "rmail:target", "value": target},
                           {"name": "rmail:inventory", "value": "Third-party Cargo and npm lockfile entries, including build, test and optional platform packages."}],
        }},
        "components": [packages[key] for key in sorted(packages)],
    }
