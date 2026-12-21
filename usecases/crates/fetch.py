"""Download the use case's sources once into the cache, check them, and record
where they came from.

Both sources are git repositories on GitHub, pinned to a commit in
``usecase.toml``: the crates.io index (every version of every crate and its
dependencies) and the RustSec advisory database. Each is fetched at that one
commit, with no history (``git fetch --depth 1``), into
``<cache>/raw/<file>/``, unless a checkout of that commit is there already.
The commit hash is the checksum: git checks every file against it.

The index checkout is about 9 GB on disk (420,000 small files) and a 1 GB
download.

``--dump`` also downloads the crates.io database dump (2.5 GB), which adds
downloads and owner counts, and extracts three of its files (crates,
downloads, owners) into ``<cache>/raw/db-dump/<timestamp>/``. The dump is
rebuilt every day and old ones are not kept, so it cannot be pinned: its
timestamp and SHA-256 go in ``provenance.json``, and the report says which
one it used. ``<cache>/raw/provenance.json`` records the URL, licence, snapshot
and commit of each source. Nothing here is committed.

Usage::

    python3 usecases/crates/fetch.py [--cache DIR] [--dump]

Standard library only, plus ``git``.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
import tarfile
import time
import urllib.request
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
DUMP_FILES = (
    "metadata.json",
    "data/crates.csv",
    "data/crate_downloads.csv",
    "data/crate_owners.csv",
)


def git(*args: str, cwd: Path) -> str:
    p = subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True)
    if p.returncode != 0:
        sys.exit(f"fetch.py: git {' '.join(args)} failed in {cwd}:\n{p.stderr.strip()}")
    return p.stdout.strip()


def head(path: Path) -> str | None:
    if not (path / ".git").exists():
        return None
    p = subprocess.run(["git", "rev-parse", "HEAD"], cwd=path, capture_output=True, text=True)
    return p.stdout.strip() if p.returncode == 0 else None


def checkout(url: str, commit: str, target: Path) -> None:
    print(f"fetching {url} at {commit[:12]} into {target}", flush=True)
    target.mkdir(parents=True, exist_ok=True)
    if not (target / ".git").exists():
        git("init", "-q", cwd=target)
    git("fetch", "-q", "--depth", "1", url, commit, cwd=target)
    git("checkout", "-q", "--force", commit, cwd=target)


def fetch_dump(src: dict, target: Path) -> dict:
    target.mkdir(parents=True, exist_ok=True)
    archive = target / "db-dump.tar.gz"
    if not archive.exists():
        print(f"downloading {src['url']} (2.5 GB)", flush=True)
        req = urllib.request.Request(src["url"], headers={"User-Agent": "ursa-usecases"})
        part = archive.with_suffix(".part")
        with urllib.request.urlopen(req, timeout=300) as resp, open(part, "wb") as f:
            while block := resp.read(1 << 20):
                f.write(block)
        part.rename(archive)
    h = hashlib.sha256()
    with open(archive, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    with tarfile.open(archive) as tar:
        top = tar.next().name.split("/")[0]
        wanted = [f"{top}/{name}" for name in DUMP_FILES]
        if not all((target / w).exists() for w in wanted):
            print(f"extracting {', '.join(DUMP_FILES)} from {top}", flush=True)
            tar.extractall(target, members=[tar.getmember(w) for w in wanted], filter="data")
    meta = json.loads((target / top / "metadata.json").read_text())
    print(f"{src['file']}: {top}, sha256 {h.hexdigest()}")
    return {
        "name": src["name"],
        "url": src["url"],
        "timestamp": meta["timestamp"],
        "sha256": h.hexdigest(),
        "licence": src["licence"],
        "checked": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "crates",
        help="default ~/.cache/ursa-usecases/crates",
    )
    ap.add_argument("--dump", action="store_true", help="also the crates.io database dump (2.5 GB)")
    a = ap.parse_args()
    with open(HERE / "usecase.toml", "rb") as f:
        spec = tomllib.load(f)
    raw = a.cache / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    provenance = []
    for src in spec["sources"]:
        if "git" not in src:
            continue
        target = raw / src["file"]
        if head(target) != src["commit"]:
            checkout(src["git"], src["commit"], target)
        got = head(target)
        print(f"{src['file']}: {got} {'ok' if got == src['commit'] else 'MISMATCH'}")
        if got != src["commit"]:
            sys.exit(f"fetch.py: {target} is at {got}, expected {src['commit']}")
        provenance.append(
            {
                "name": src["name"],
                "url": src["git"],
                "commit": got,
                "licence": src["licence"],
                "snapshot": src["snapshot"],
                "checked": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            }
        )
    for src in spec["sources"]:
        if src.get("dump") and a.dump:
            provenance.append(fetch_dump(src, raw / src["file"]))
    (raw / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
