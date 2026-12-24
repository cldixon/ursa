"""Download SNAP's Amazon co-purchase files once into the cache.

Reads the sources from ``usecase.toml`` and writes ``<cache>/raw/<file>`` and
``<cache>/raw/provenance.json`` (URL, licence note, SHA-256, size, time).
Nothing here is committed. The sample needs none of it: it is generated.

SNAP publishes no checksums, and this script was written where
snap.stanford.edu is blocked, so ``sha256`` in ``usecase.toml`` is empty until
the first real download. An empty checksum is reported as NOT PINNED, and the
digest to paste is printed; a wrong one fails.

    python3 usecases/co-purchase/fetch.py [--cache DIR]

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
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def download(url: str, target: Path) -> None:
    print(f"downloading {url}", flush=True)
    tmp = target.with_suffix(target.suffix + ".part")
    req = urllib.request.Request(url, headers={"User-Agent": "ursa-usecases"})
    with urllib.request.urlopen(req, timeout=120) as resp, open(tmp, "wb") as f:
        while block := resp.read(1 << 20):
            f.write(block)
    tmp.rename(target)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "co-purchase",
        help="default ~/.cache/ursa-usecases/co-purchase",
    )
    a = ap.parse_args()
    with open(HERE / "usecase.toml", "rb") as f:
        spec = tomllib.load(f)
    raw = a.cache / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    provenance, bad = [], []
    for src in spec["sources"]:
        if src.get("generated"):
            continue
        target = raw / src["file"]
        if not target.exists():
            download(src["url"], target)
        digest = sha256(target)
        state = "ok" if digest == src["sha256"] else "MISMATCH" if src["sha256"] else "NOT PINNED"
        print(f"{src['file']}: {target.stat().st_size:,} bytes, sha256 {digest} {state}")
        if state == "MISMATCH":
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
