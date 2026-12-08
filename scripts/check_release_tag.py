"""Require the remote release tag to resolve to the commit tested by CI."""
import json
import os
import subprocess
import sys
from urllib.parse import quote


def check_tag(repository, tag, tested_commit, read_object):
    base = f"repos/{repository}/git"
    obj = read_object(f"{base}/ref/tags/{quote(tag, safe='')}")["object"]
    while obj["type"] == "tag":
        obj = read_object(f"{base}/tags/{obj['sha']}")["object"]
    if obj["type"] != "commit" or obj["sha"] != tested_commit:
        raise ValueError(f"Release tag {tag} no longer points to the tested commit")


if __name__ == "__main__":
    def github(path):
        return json.loads(subprocess.check_output(["gh", "api", path]))

    check_tag(os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_REF_NAME"], sys.argv[1], github)
