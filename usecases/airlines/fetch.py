"""Download the OpenFlights files once into the cache, check them, and record
where they came from.

Each source in ``usecase.toml`` that is not ``manual`` is downloaded from its
pinned URL to ``<cache>/raw/<file>``, unless it is there already, and its
SHA-256 is checked against the one in ``usecase.toml``. ``<cache>/raw/
provenance.json`` records the URL, licence, snapshot, checksum and download
time of each. Nothing here is committed.

The T-100 data (``mid``) is ``manual``: transtats.bts.gov needs a browser
download. Put the CSV at ``<cache>/raw/t100/`` and this script checks it is
there. See README.md.

Usage::

    python3 usecases/airlines/fetch.py [--cache DIR]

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


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "airlines",
        help="default ~/.cache/ursa-usecases/airlines",
    )
    a = ap.parse_args()
    with open(HERE / "usecase.toml", "rb") as f:
        spec = tomllib.load(f)
    raw = a.cache / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    provenance, bad = [], []
    for src in spec["sources"]:
        target = raw / src["file"]
        if src.get("manual"):
            state = "present" if target.exists() else "missing (download by hand, see README.md)"
            print(f"{src['name']}: {state}")
            continue
        if not target.exists():
            print(f"downloading {src['url']}", flush=True)
            tmp = target.with_suffix(target.suffix + ".part")
            with urllib.request.urlopen(src["url"], timeout=120) as resp, open(tmp, "wb") as f:
                while block := resp.read(1 << 20):
                    f.write(block)
            tmp.rename(target)
        digest = sha256(target)
        ok = digest == src["sha256"]
        print(
            f"{src['name']}: {target.stat().st_size:,} bytes, sha256 {'ok' if ok else 'MISMATCH'}"
        )
        if not ok:
            bad.append(f"{target}: sha256 {digest}, expected {src['sha256']}")
        provenance.append(
            {
                "name": src["name"],
                "url": src["url"],
                "licence": src["licence"],
                "snapshot": src["snapshot"],
                "sha256": digest,
                "bytes": target.stat().st_size,
                "checked": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            }
        )
    (raw / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
    for b in bad:
        print(f"fetch.py: {b}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
