"""Download the use case's sources once into the cache and record where they
came from.

- The official test data set (the committed sample): the
  ``ldbc/ldbc_snb_interactive_v1_impls`` git repository, pinned to the commit in
  ``usecase.toml``. The commit is the checksum.
- SF1 and SF10: LDBC's pre-generated BI data sets in the composite-merged-fk
  layout (``.tar.zst``), unpacked with ``tar`` and ``unzstd``. The archive is
  checked against the SHA-256 in ``usecase.toml`` (while that is empty, the
  script prints the one it got), and every unpacked file against the MD5 sums
  LDBC publishes in an archive of their own.
- With ``interactive-sf1``: LDBC's Interactive v1 data set at scale factor 1, its
  parameters, and LDBC's own expected answers (``compare/validate.py``).
- With ``sf1`` or ``sf10``, LDBC's parameters for the BI queries (one ``.zip`` for
  all scale factors), which ``prep.py`` uses.

Usage::

    python3 usecases/ldbc-snb/fetch.py --sizes sample          # GitHub only
    python3 usecases/ldbc-snb/fetch.py --sizes sf1             # datasets.ldbcouncil.org
    python3 usecases/ldbc-snb/fetch.py --sizes interactive-sf1 # the same host
    python3 usecases/ldbc-snb/fetch.py --sizes sample,sf10     # the default

Everything goes under ``<cache>/raw/``; nothing is committed. Standard library
only, plus ``git``, ``tar`` and ``unzstd`` (the zstd package); where ``unzstd``
is missing, the ``zstandard`` Python package unpacks instead.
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
import tarfile
import time
import urllib.request
import zipfile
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
    part = target.with_name(target.name + ".part")
    shutil.rmtree(part, ignore_errors=True)
    if shutil.which("unzstd"):
        print(f"unpacking {archive.name}", flush=True)
        part.mkdir(parents=True)
        run("tar", "--use-compress-program=unzstd", "-xf", str(archive), "-C", str(part))
    else:
        try:
            import zstandard
        except ImportError:
            sys.exit(
                "fetch.py: unzstd not found; install zstd (brew install zstd, apt install zstd) "
                "or run this script with a Python that has the zstandard package"
            )
        print(f"unpacking {archive.name} with the zstandard package", flush=True)
        part.mkdir(parents=True)
        with (
            open(archive, "rb") as f,
            zstandard.ZstdDecompressor().stream_reader(f) as z,
            tarfile.open(fileobj=z, mode="r|") as t,
        ):
            t.extractall(part, filter="data")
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


def check_pin(src: dict, archive: Path) -> str:
    sha = digest(archive, "sha256")
    if src["sha256"] and src["sha256"] != sha:
        sys.exit(f"fetch.py: {archive.name}: sha256 {sha}, usecase.toml has {src['sha256']}")
    pinned = "ok" if src["sha256"] else sha + " (not pinned yet: add it to usecase.toml)"
    print(f"{archive.name}: {archive.stat().st_size:,} bytes; sha256 {pinned}", flush=True)
    return sha


def fetch_plain(src: dict, raw: Path) -> dict:
    """An archive with no published sums to check against."""
    archive = raw / Path(src["url"]).name
    download(src["url"], archive)
    sha = check_pin(src, archive)
    unpack(archive, raw / src["file"])
    return {"url": src["url"], "sha256": sha}


def check_md5s(src: dict, raw: Path, target: Path) -> int:
    """Check every unpacked file against LDBC's list for this data set. The sums
    are of the files, not of the archive."""
    archive = raw / Path(src["md5sums"]).name
    download(src["md5sums"], archive)
    sums = raw / "md5sums"
    unpack(archive, sums)
    name = Path(src["url"]).name.removesuffix(".tar.zst")
    lists = sorted(p for p in sums.rglob(f"{name}-md5sum.txt") if not p.name.startswith("._"))
    if not lists:
        sys.exit(f"fetch.py: LDBC's MD5 archive has no list for {name}")
    listed = [ln.split(maxsplit=1) for ln in lists[0].read_text().splitlines() if ln.strip()]
    bad = [f for md5, f in listed if not (target / f).exists() or digest(target / f, "md5") != md5]
    if bad:
        sys.exit(f"fetch.py: {len(bad)} of {len(listed)} files differ from LDBC's MD5s: {bad[0]}")
    print(f"{name}: {len(listed)} files match LDBC's MD5 sums", flush=True)
    return len(listed)


def fetch_archive(src: dict, raw: Path) -> dict:
    archive = raw / Path(src["url"]).name
    download(src["url"], archive)
    sha = check_pin(src, archive)
    unpack(archive, raw / src["file"])
    return {
        "url": src["url"],
        "sha256": sha,
        "md5_files_checked": check_md5s(src, raw, raw / src["file"]),
    }


def fetch_params(src: dict, raw: Path) -> dict:
    archive = raw / Path(src["url"]).name
    download(src["url"], archive)
    sha = check_pin(src, archive)
    target = raw / src["file"]
    if not target.exists():
        part = target.with_name(target.name + ".part")
        shutil.rmtree(part, ignore_errors=True)
        with zipfile.ZipFile(archive) as z:
            z.extractall(part, [n for n in z.namelist() if not n.startswith("__MACOSX")])
        part.rename(target)
    return {"url": src["url"], "sha256": sha}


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
        "--sizes",
        default="sample,sf10",
        help="of sample, sf1, sf10, interactive-sf1 (default sample,sf10)"
    )
    a = ap.parse_args()
    with open(HERE / "usecase.toml", "rb") as f:
        sources = {s["file"]: s for s in tomllib.load(f)["sources"]}
    names = {
        "sample": ["ldbc_snb_interactive_v1_impls"],
        "sf1": ["bi-sf1", "bi-parameters"],
        "sf10": ["bi-sf10", "bi-parameters"],
        "interactive-sf1": [
            "interactive-sf1",
            "interactive-sf1-parameters",
            "interactive-validation",
        ],
    }
    raw = a.cache / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    log = raw / "provenance.json"
    done = json.loads(log.read_text()) if log.exists() else {}
    sizes = a.sizes.split(",")
    for size in sizes:
        if size not in names:
            ap.error(f"--sizes: {size!r} is not one of {', '.join(names)}")
    for name in dict.fromkeys(f for s in sizes for f in names[s]):
        src = sources[name]
        if "git" in src:
            rec = fetch_git(src, raw / src["file"])
        elif name == "bi-parameters":
            rec = fetch_params(src, raw)
        elif "md5sums" in src:
            rec = fetch_archive(src, raw)
        else:
            rec = fetch_plain(src, raw)
        rec.update(name=src["name"], licence=src["licence"], snapshot=src["snapshot"])
        rec["checked"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        done[src["file"]] = rec
        log.write_text(json.dumps(done, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
