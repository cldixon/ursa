"""Publish the airlines use case's data to the public datasets bucket, served at
https://data.ursagraph.dev/usecases/airlines/v1/.

What it publishes, from the fetch cache (``--cache``, as ``fetch.py``):

- ``openflights/``: the three OpenFlights files, as downloaded (raw).
- ``t100/raw/``: every BTS T-100 Domestic Segment file in ``<cache>/raw/t100/``
  (``db28seg*.asc``, the pipe-delimited "Data Bank 28DS" export), as downloaded.
- ``t100/segment/year=YYYY/month=MM/data.parquet``: the same rows, one Parquet
  file per month with named columns, written by ``ursa`` (``t100_segment.sql``).
  Hive-style directories: ``year`` and ``month`` come from the path.
- ``mid/``: the prepared T-100 graph over every published month,
  ``nodes.parquet``, ``edges.parquet`` and ``freight.parquet`` (``prep_mid.sql``), for
  ``run.py --size mid --data https://data.ursagraph.dev/usecases/airlines/v1/mid``.
- ``sample/``: the prepared OpenFlights graph, ``nodes.parquet`` and
  ``edges.parquet`` (and the empty ``freight.parquet``), from this directory's ``sample/``.
- ``manifest.json``: every file's path, size, SHA-256 and source, and each
  source's licence and origin.

A file is uploaded only when its SHA-256 differs from the published
manifest's, so adding a month uploads that month's files and the manifest.
Months in a newer file replace the same months from an older one (BTS revises
recent months).

Uploads go through the Cloudflare API with ``CLOUDFLARE_API_TOKEN`` (R2 edit
permission); ``CLOUDFLARE_ACCOUNT_ID`` is looked up when not set.

Usage::

    python3 usecases/airlines/publish.py [--cache DIR] [--dry-run]

Standard library only, plus ``ursa`` on the PATH (or ``--ursa``).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
BUCKET = "ursa-datasets"
PREFIX = "usecases/airlines/v1"
BASE_URL = f"https://data.ursagraph.dev/{PREFIX}"
# The prepared files of each size, under mid/ and sample/.
PREPARED = ("nodes.parquet", "edges.parquet", "freight.parquet", "monthly.parquet", "eas.csv")
API = "https://api.cloudflare.com/client/v4"
# Cloudflare turns away Python's default User-Agent.
USER_AGENT = "ursa-usecases (+https://ursagraph.dev)"

CONTENT_TYPES = {
    ".parquet": "application/vnd.apache.parquet",
    ".json": "application/json",
    ".dat": "text/plain; charset=utf-8",
    ".asc": "text/plain; charset=utf-8",
    ".md": "text/markdown; charset=utf-8",
    ".csv": "text/csv; charset=utf-8",
}

T100_SOURCE = {
    "name": "BTS T-100 Domestic Segment (Data Bank 28DS), all carriers",
    "url": "https://www.transtats.bts.gov/Tables.asp?QO_VQ=EEE",
    "licence": "US government work, public domain",
    "layout": "pipe-delimited, no header, 28 fields and a trailing '|'; "
    "the columns are named in t100_segment.sql",
}


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def find_ursa(given: str | None) -> str:
    for cand in (given, shutil.which("ursa"), str(REPO / "target/release/ursa")):
        if cand and Path(cand).exists():
            return cand
    sys.exit("publish.py: no ursa binary; build it or pass --ursa")


def months_in(path: Path) -> list[tuple[int, int]]:
    seen = set()
    with open(path, encoding="latin-1") as f:
        for line in f:
            y, m = line.split("|", 2)[:2]
            seen.add((int(y), int(m)))
    return sorted(seen)


def partition_t100(raw_files: list[Path], stage: Path, ursa: str) -> list[dict]:
    """One Parquet file per month; a month in a later file wins."""
    owner: dict[tuple[int, int], Path] = {}
    for f in raw_files:  # sorted by name: db28seg files name their months
        for ym in months_in(f):
            owner[ym] = f
    # The comment lines name the placeholders too: drop them before filling in.
    template = "\n".join(
        line
        for line in (HERE / "t100_segment.sql").read_text().splitlines()
        if not line.startswith("--")
    )
    out = []
    for (y, m), src in sorted(owner.items()):
        target = stage / f"t100/segment/year={y}/month={m:02d}/data.parquet"
        target.parent.mkdir(parents=True, exist_ok=True)
        sql = (
            template.replace("{src}", src.resolve().as_posix())
            .replace("{year}", str(y))
            .replace("{month}", str(m))
            .replace("{out}", target.as_posix())
        )
        script = stage / "t100_segment.sql"
        script.write_text(sql)
        res = subprocess.run(
            [ursa, "--format", "csv", "-f", str(script)], capture_output=True, text=True
        )
        script.unlink()
        if res.returncode != 0:
            sys.exit(f"publish.py: ursa failed on {y}-{m:02d}: {res.stderr}")
        rows = int(res.stdout.strip().splitlines()[-1])
        print(f"t100 {y}-{m:02d}: {rows:,} rows from {src.name}")
        out.append({"path": target, "year": y, "month": m, "rows": rows, "from": src.name})
    return out


def cf_request(
    method: str, url: str, token: str, data: bytes | None = None, headers: dict | None = None
) -> bytes:
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Authorization", f"Bearer {token}")
    req.add_header("User-Agent", USER_AGENT)
    for k, v in (headers or {}).items():
        req.add_header(k, v)
    for attempt in range(4):
        try:
            with urllib.request.urlopen(req, timeout=600) as resp:
                return resp.read()
        except urllib.error.HTTPError as e:
            if e.code < 500 or attempt == 3:
                raise
        except urllib.error.URLError:
            if attempt == 3:
                raise
        time.sleep(2**attempt)
    raise AssertionError


def account_id(token: str) -> str:
    if os.environ.get("CLOUDFLARE_ACCOUNT_ID"):
        return os.environ["CLOUDFLARE_ACCOUNT_ID"]
    accounts = json.loads(cf_request("GET", f"{API}/accounts", token))["result"]
    if len(accounts) != 1:
        sys.exit("publish.py: set CLOUDFLARE_ACCOUNT_ID (the token sees several accounts)")
    return accounts[0]["id"]


def published_manifest() -> dict:
    try:
        req = urllib.request.Request(
            f"{BASE_URL}/manifest.json", headers={"User-Agent": USER_AGENT}
        )
        with urllib.request.urlopen(req, timeout=60) as resp:
            return json.load(resp)
    except urllib.error.HTTPError as e:
        if e.code == 404:
            return {"files": []}
        raise


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "airlines",
    )
    ap.add_argument("--ursa")
    ap.add_argument("--dry-run", action="store_true", help="build and list, upload nothing")
    a = ap.parse_args()
    ursa = find_ursa(a.ursa)
    with open(HERE / "usecase.toml", "rb") as f:
        spec = tomllib.load(f)
    raw = a.cache / "raw"

    stage = Path(tempfile.mkdtemp(prefix="ursa-publish-"))
    files: list[dict] = []

    def add(src: Path, rel: str, source: str, kind: str, **extra) -> None:
        dst = stage / rel
        if src != dst:
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dst)
        files.append(
            {
                "path": rel,
                "bytes": dst.stat().st_size,
                "sha256": sha256(dst),
                "source": source,
                "kind": kind,
                **extra,
            }
        )

    sources = []
    for s in spec["sources"]:
        if s.get("manual") or s.get("manifest"):
            continue
        path = raw / s["file"]
        if not path.exists():
            sys.exit(f"publish.py: {path} missing; run fetch.py first")
        if sha256(path) != s["sha256"]:
            sys.exit(f"publish.py: {path} does not match the SHA-256 in usecase.toml")
        add(path, f"openflights/{s['file']}", s["name"], "raw")
        sources.append(
            {
                "name": s["name"],
                "url": s.get("origin", s["url"]),
                "licence": s["licence"],
                "snapshot": s["snapshot"],
            }
        )

    t100_raw = sorted((raw / "t100").glob("db28seg*.asc"))
    if t100_raw:
        sources.append(T100_SOURCE)
        for f in t100_raw:
            add(f, f"t100/raw/{f.name}", T100_SOURCE["name"], "raw")
        for p in partition_t100(t100_raw, stage, ursa):
            add(
                p["path"],
                p["path"].relative_to(stage).as_posix(),
                T100_SOURCE["name"],
                "prepared",
                year=p["year"],
                month=p["month"],
                rows=p["rows"],
                built_from=p["from"],
            )
        # The prepared mid graph over every month, for run.py --data <URL>/mid.
        sys.path.insert(0, str(HERE))
        from prep import build_mid

        months = sorted(stage.glob("t100/segment/year=*/month=*/data.parquet"))
        build_mid(
            [p.as_posix() for p in months],
            (stage / "openflights/airports.dat").as_posix(),
            stage / "mid",
            ursa,
        )
        first, last = (f"{p.parts[-3][5:]}-{p.parts[-2][6:]}" for p in (months[0], months[-1]))
        for name in PREPARED:
            add(
                stage / "mid" / name,
                f"mid/{name}",
                f"{T100_SOURCE['name']}, {first} to {last} (prepared by prep_mid.sql)",
                "prepared",
            )

    for name in PREPARED:
        add(
            HERE / "sample" / name,
            f"sample/{name}",
            "OpenFlights (prepared by prep_sample.sql)",
            "prepared",
        )

    manifest = {
        "dataset": "airlines",
        "version": "v1",
        "base_url": BASE_URL + "/",
        "updated": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "sources": sources,
        "files": files,
    }
    (stage / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")

    before = {f["path"]: f["sha256"] for f in published_manifest().get("files", [])}
    todo = [f["path"] for f in files if before.get(f["path"]) != f["sha256"]] + ["manifest.json"]
    print(f"{len(files)} files staged in {stage}; {len(todo) - 1} changed")
    if a.dry_run:
        for rel in todo:
            print(f"  would upload {rel}")
        return 0
    token = os.environ.get("CLOUDFLARE_API_TOKEN")
    if not token:
        sys.exit("publish.py: set CLOUDFLARE_API_TOKEN")
    acct = account_id(token)
    for rel in todo:
        path = stage / rel
        url = f"{API}/accounts/{acct}/r2/buckets/{BUCKET}/objects/{PREFIX}/{rel}"
        ctype = CONTENT_TYPES.get(path.suffix, "application/octet-stream")
        cache = "public, max-age=300" if rel == "manifest.json" else "public, max-age=3600"
        cf_request(
            "PUT", url, token, path.read_bytes(), {"Content-Type": ctype, "Cache-Control": cache}
        )
        print(f"uploaded {BASE_URL}/{rel} ({path.stat().st_size:,} bytes)")
    shutil.rmtree(stage)
    return 0


if __name__ == "__main__":
    sys.exit(main())
