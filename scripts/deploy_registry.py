#!/usr/bin/env python3
"""Build and smoke-test on Boat, then publish and deploy with GitHub Actions."""

import hashlib
import re
import subprocess
import sys
import tempfile
from pathlib import Path


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def main():
    if len(sys.argv) > 2:
        raise SystemExit("usage: python3 scripts/deploy_registry.py [commit]")
    if len(sys.argv) == 1 and output("git", "status", "--porcelain"):
        raise SystemExit("commit your changes or specify the revision to deploy")
    rev = output("git", "rev-parse", "--verify", "--end-of-options",
                 (sys.argv[1] if len(sys.argv) == 2 else "HEAD") + "^{commit}")
    if not re.fullmatch("[0-9a-f]{40}", rev):
        raise SystemExit("expected a full Git commit")
    subprocess.run(["git", "fetch", "origin", "main"], check=True)
    subprocess.run(["git", "merge-base", "--is-ancestor", rev, "origin/main"], check=True)
    repo = "amxv/denju"
    image = f"ghcr.io/amxv/denju-server:git-{rev}"
    subprocess.run(["boatparty", "run", "registry-image", rev], check=True)
    with tempfile.TemporaryDirectory(prefix="denju-registry-") as local:
        archive = Path(local) / "registry.tar.gz"
        remote = output("boatparty", "shell", "--", "mktemp", "-d", "/tmp/denju-publish.XXXXXXXX")
        if not re.fullmatch(r"/tmp/denju-publish\.[A-Za-z0-9]+", remote):
            raise SystemExit("unexpected sandbox temporary directory")
        try:
            subprocess.run(["boatparty", "shell", "--", "sh", "-c",
                            'set -eu; cd "$1"; docker save -o registry.tar "$2"; gzip -1n registry.tar',
                            "sh", remote, image], check=True)
            subprocess.run(["boatparty", "fetch", remote + "/registry.tar.gz", str(archive)], check=True)
        finally:
            subprocess.run(["boatparty", "shell", "--", "sh", "-c",
                            'for f in registry.tar registry.tar.gz; do if test -f "$1/$f"; then unlink "$1/$f"; fi; done; rmdir "$1"',
                            "sh", remote], check=True)
        with archive.open("rb") as f:
            sha = hashlib.file_digest(f, "sha256").hexdigest()
        tag = f"registry-transfer-{rev}-{sha[:16]}"
        existing = subprocess.run(["gh", "release", "view", tag, "--repo", repo,
                                   "--json", "isDraft", "--jq", ".isDraft"],
                                  capture_output=True, text=True)
        if existing.returncode:
            subprocess.run(["gh", "release", "create", tag, "--repo", repo, "--draft",
                            "--target", rev, "--title", f"Registry transfer {rev}",
                            "--notes", f"Tested Boat image archive SHA-256: {sha}", str(archive)], check=True)
        elif existing.stdout.strip() != "true":
            raise SystemExit("transfer tag already belongs to a published release")
        subprocess.run(["gh", "workflow", "run", "registry-publish.yml", "--repo", repo,
                        "--ref", "main", "-f", f"revision={rev}", "-f", f"checksum={sha}"], check=True)


if __name__ == "__main__":
    main()
