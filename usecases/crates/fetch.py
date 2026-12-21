"""Download the use case's sources once into the cache, check them, and record
where they came from.

Both sources are git repositories on GitHub, pinned to a commit in
``usecase.toml``: the crates.io index (every version of every crate and its
dependencies) and the RustSec advisory database. Each is fetched at that one
commit, with no history (``git fetch --depth 1``), into
``<cache>/raw/<file>/``, unless a checkout of that commit is there already.
The commit hash is the checksum: git checks every file against it.

The index checkout is about 9 GB on disk (420,000 small files) and a 1 GB
download. ``<cache>/raw/provenance.json`` records the URL, licence, snapshot
and commit of each source. Nothing here is committed.

Usage::

    python3 usecases/crates/fetch.py [--cache DIR]

Standard library only, plus ``git``.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent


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


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "crates",
        help="default ~/.cache/ursa-usecases/crates",
    )
    a = ap.parse_args()
    with open(HERE / "usecase.toml", "rb") as f:
        spec = tomllib.load(f)
    raw = a.cache / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    provenance = []
    for src in spec["sources"]:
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
    (raw / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
