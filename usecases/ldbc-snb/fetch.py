"""Download the use case's sources once into the cache and record where they
came from.

- The official test data set (the committed sample): the
  ``ldbc/ldbc_snb_interactive_v1_impls`` git repository, pinned to the commit in
  ``usecase.toml``. The commit is the checksum.
- SF1 and SF10: LDBC's pre-generated BI data sets in the composite-merged-fk
  layout (``.tar.zst``), unpacked with ``tar`` and ``unzstd``. LDBC publishes MD5
  sums as a separate archive, which is downloaded too and checked against.
  ``usecase.toml`` can also pin a SHA-256: once it is set, a different file is
  an error; while it is empty, the script prints the one it got.

Usage::

    python3 usecases/ldbc-snb/fetch.py --sizes sample          # GitHub only
    python3 usecases/ldbc-snb/fetch.py --sizes sf1             # datasets.ldbcouncil.org
    python3 usecases/ldbc-snb/fetch.py --sizes sample,sf10     # the default

Everything goes under ``<cache>/raw/``; nothing is committed. Standard library
only, plus ``git``, ``tar`` and ``unzstd`` (the zstd package).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
USER_AGENT = "ursa-usecases (+https://ursagraph.dev)"


def run(*cmd: str, cwd: Path | None = None) -> str:
    p = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True)
    if p.returncode != 0:
        sys.exit(f"fetch.py: {' '.join(cmd)} failed:\n{p.stderr.strip()}")
    return p.stdout.strip()


def digest(path: Path, kind: str) -> str:
    with open(path, "rb") as f:
        return hashlib.file_digest(f, kind).hexdigest()


def download(url: str, target: Path) -> None:
    if target.exists():
        return
    print(f"downloading {url}", flush=True)
    target.parent.mkdir(parents=True, exist_ok=True)
    part = target.with_name(target.name + ".part")
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=300) as resp, open(part, "wb") as f:
        shutil.copyfileobj(resp, f, 1 << 20)
    part.rename(target)


def unpack(archive: Path, target: Path) -> None:
    """Extract into ``target`` through a temporary directory, so a target that
    exists is a complete one."""
    if target.exists():
        return
    if not shutil.which("unzstd"):
        sys.exit("fetch.py: unzstd not found; install zstd (brew install zstd, apt install zstd)")
    print(f"unpacking {archive.name}", flush=True)
    part = target.with_name(target.name + ".part")
    shutil.rmtree(part, ignore_errors=True)
    part.mkdir(parents=True)
    run("tar", "--use-compress-program=unzstd", "-xf", str(archive), "-C", str(part))
    part.rename(target)


def fetch_git(src: dict, target: Path) -> dict:
    if not (target / ".git").exists():
        target.mkdir(parents=True, exist_ok=True)
        run("git", "init", "-q", cwd=target)
    have = subprocess.run(
        ["git", "rev-parse", "-q", "--verify", "HEAD"], cwd=target, capture_output=True, text=True
    )
    if have.stdout.strip() != src["commit"]:
        print(f"fetching {src['git']} at {src['commit'][:12]}", flush=True)
        run("git", "fetch", "-q", "--depth", "1", src["git"], src["commit"], cwd=target)
        run("git", "checkout", "-q", "--force", src["commit"], cwd=target)
    got = run("git", "rev-parse", "HEAD", cwd=target)
    if got != src["commit"]:
        sys.exit(f"fetch.py: {target} is at {got}, expected {src['commit']}")
    print(f"{src['file']}: commit {got} ok")
    return {"url": src["git"], "commit": got}


def published_md5(src: dict, raw: Path) -> str | None:
    """The MD5 LDBC publishes for this archive, or None if its list lacks it."""
    archive = raw / Path(src["md5sums"]).name
    download(src["md5sums"], archive)
    sums = raw / "md5sums"
    unpack(archive, sums)
    name = Path(src["url"]).name
    for f in sorted(p for p in sums.rglob("*") if p.is_file()):
        for line in f.read_text(errors="replace").splitlines():
            m = re.match(r"([0-9a-f]{32})\s+\*?(\S+)", line)
            if m and Path(m.group(2)).name == name:
                return m.group(1)
    return None


def fetch_archive(src: dict, raw: Path) -> dict:
    archive = raw / Path(src["url"]).name
    download(src["url"], archive)
    sha, md5 = digest(archive, "sha256"), digest(archive, "md5")
    want = published_md5(src, raw)
    if want and want != md5:
        sys.exit(f"fetch.py: {archive.name}: md5 {md5}, LDBC publishes {want}")
    if src["sha256"] and src["sha256"] != sha:
        sys.exit(f"fetch.py: {archive.name}: sha256 {sha}, usecase.toml has {src['sha256']}")
    print(
        f"{archive.name}: {archive.stat().st_size:,} bytes; md5 "
        f"{'ok' if want else 'not in the published list'}; sha256 "
        f"{'ok' if src['sha256'] else sha + ' (not pinned yet: add it to usecase.toml)'}"
    )
    unpack(archive, raw / src["file"])
    return {"url": src["url"], "sha256": sha, "md5": md5, "md5_published": want}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "ldbc-snb",
        help="default ~/.cache/ursa-usecases/ldbc-snb",
    )
    ap.add_argument(
        "--sizes", default="sample,sf10", help="of sample, sf1, sf10 (default sample,sf10)"
    )
    a = ap.parse_args()
    with open(HERE / "usecase.toml", "rb") as f:
        sources = {s["file"]: s for s in tomllib.load(f)["sources"]}
    names = {"sample": "ldbc_snb_interactive_v1_impls", "sf1": "bi-sf1", "sf10": "bi-sf10"}
    raw = a.cache / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    log = raw / "provenance.json"
    done = json.loads(log.read_text()) if log.exists() else {}
    for size in a.sizes.split(","):
        if size not in names:
            ap.error(f"--sizes: {size!r} is not one of {', '.join(names)}")
        src = sources[names[size]]
        rec = fetch_git(src, raw / src["file"]) if "git" in src else fetch_archive(src, raw)
        rec.update(name=src["name"], licence=src["licence"], snapshot=src["snapshot"])
        rec["checked"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        done[src["file"]] = rec
        log.write_text(json.dumps(done, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
