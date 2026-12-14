"""Download the use case's files once into the cache, check them, and record
where they came from.

Every file comes from https://data.ursagraph.dev/usecases/airlines/v1/, the
public mirror ``publish.py`` writes. Each source in ``usecase.toml`` is
downloaded from its URL to ``<cache>/raw/<file>``, unless it is there
already, and its SHA-256 is checked against the one in ``usecase.toml``.

A source with ``manifest = true`` (BTS T-100, for ``mid``) is a set of monthly
Parquet files: its URL is the mirror's ``manifest.json``, which lists each
month's file and SHA-256. By default the latest 12 months are downloaded, to
``<cache>/raw/t100/segment/year=YYYY/month=MM/data.parquet``; ``--months all``
takes every month, ``--months 2026-01,2026-02`` some.

``<cache>/raw/provenance.json`` records the URL, licence, snapshot, checksum
and download time of each file. Nothing here is committed.

Usage::

    python3 usecases/airlines/fetch.py [--cache DIR] [--sizes sample,mid] [--months N|all|LIST]

Standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
import time
import urllib.request
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
# Cloudflare turns away Python's default User-Agent.
USER_AGENT = "ursa-usecases (+https://ursagraph.dev)"


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def download(url: str, target: Path) -> None:
    print(f"downloading {url}", flush=True)
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp = target.with_suffix(target.suffix + ".part")
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=120) as resp, open(tmp, "wb") as f:
        while block := resp.read(1 << 20):
            f.write(block)
    tmp.rename(target)


def pick_months(entries: list[dict], months: str) -> list[dict]:
    entries = sorted(entries, key=lambda e: (e["year"], e["month"]))
    if months == "all":
        return entries
    if months.isdigit():
        return entries[-int(months) :]
    wanted = {tuple(int(x) for x in m.split("-")) for m in months.split(",")}
    picked = [e for e in entries if (e["year"], e["month"]) in wanted]
    missing = wanted - {(e["year"], e["month"]) for e in picked}
    if missing:
        sys.exit(f"fetch.py: not in the manifest: {sorted(missing)}")
    return picked


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "airlines",
        help="default ~/.cache/ursa-usecases/airlines",
    )
    ap.add_argument(
        "--sizes",
        default="sample,mid",
        help="which sizes' sources: sample (OpenFlights), mid (T-100); default both",
    )
    ap.add_argument(
        "--months",
        default="12",
        help="T-100 months: the latest N (default 12), 'all', or a list like 2026-01,2026-02",
    )
    a = ap.parse_args()
    sizes = set(a.sizes.split(","))
    with open(HERE / "usecase.toml", "rb") as f:
        spec = tomllib.load(f)
    raw = a.cache / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    provenance, bad = [], []

    def check(src: dict, target: Path, url: str, expected: str) -> None:
        if not target.exists():
            download(url, target)
        digest = sha256(target)
        ok = digest == expected
        print(
            f"{target.relative_to(raw)}: {target.stat().st_size:,} bytes, "
            f"sha256 {'ok' if ok else 'MISMATCH'}"
        )
        if not ok:
            bad.append(f"{target}: sha256 {digest}, expected {expected}")
        provenance.append(
            {
                "name": src["name"],
                "url": url,
                "origin": src.get("origin", url),
                "licence": src["licence"],
                "snapshot": src["snapshot"],
                "sha256": digest,
                "bytes": target.stat().st_size,
                "checked": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            }
        )

    for src in spec["sources"]:
        if src.get("manifest"):
            if "mid" not in sizes:
                continue
            req = urllib.request.Request(src["url"], headers={"User-Agent": USER_AGENT})
            with urllib.request.urlopen(req, timeout=60) as resp:
                manifest = json.load(resp)
            prefix = src["file"].split("/", 1)[0] + "/"  # t100/
            entries = [
                f
                for f in manifest["files"]
                if f["path"].startswith(src["file"] + "/") and "year" in f
            ]
            for e in pick_months(entries, a.months):
                target = raw / e["path"]
                assert e["path"].startswith(prefix)
                check(src, target, manifest["base_url"] + e["path"], e["sha256"])
            continue
        if "sample" not in sizes:
            continue
        check(src, raw / src["file"], src["url"], src["sha256"])
    (raw / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
    for b in bad:
        print(f"fetch.py: {b}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
