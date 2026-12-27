"""Download the real sources once into ``<cache>/raw/`` and record where they
came from, for ``prep.py --size mid``. The sample needs none of this.

GLEIF alone by default: one publish, pinned in ``usecase.toml`` with the SHA-256
of each file, which must match. ``--publish YYYYMMDD-HHMM`` takes another
(GLEIF publishes at 00:00, 08:00 and 16:00 UTC), with no checksum to check.

The other two are rebuilt daily, so there is no version to pin in advance:
``--date`` picks the day. ``<cache>/raw/provenance.json`` records every file's
URL, size, SHA-256 and check time. A file that is already there is kept, so one
downloaded by hand works too: save it under the name ``usecase.toml`` gives.

``--psc-parts N`` adds the Companies House register, which is split into numbered
parts: N is the one in ``..._1ofN.zip`` on its download page. It keeps only the
latest day.

``--accept-non-commercial`` adds OpenSanctions, which is CC BY-NC 4.0. Commercial
use needs a licence from them.

Usage::

    python3 usecases/ownership/fetch.py [--publish YYYYMMDD-HHMM] [--cache DIR] \\
        [--date YYYY-MM-DD] [--psc-parts N] [--accept-non-commercial]

Standard library only. The GLEIF and OpenSanctions parts have been run; the
Companies House part has not.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
import time
import urllib.request
from datetime import date
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
USER_AGENT = "python-fetch/1.0"


def download(url: str, target: Path) -> None:
    print(f"downloading {url}", flush=True)
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp = target.with_name(target.name + ".part")
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=300) as resp, open(tmp, "wb") as f:
        while block := resp.read(1 << 20):
            f.write(block)
    tmp.rename(target)


def sha256(path: Path) -> str:
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--publish", help="another GLEIF publish, YYYYMMDD-HHMM (default: the pinned)")
    ap.add_argument("--date", type=date.fromisoformat, default=date.today(), help="default: today")
    ap.add_argument("--psc-parts", type=int, help="also the UK register, in this many parts")
    ap.add_argument(
        "--accept-non-commercial",
        action="store_true",
        help="also OpenSanctions, free for non-commercial use only",
    )
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "ownership",
        help="default ~/.cache/ursa-usecases/ownership",
    )
    a = ap.parse_args()
    with open(HERE / "usecase.toml", "rb") as f:
        spec = tomllib.load(f)
    want = {"gleif"}
    want |= {"psc"} if a.psc_parts else set()
    want |= {"opensanctions"} if a.accept_non_commercial else set()
    raw = a.cache / "raw"
    provenance = []
    for src in spec["sources"]:
        if src["group"] not in want:
            continue
        snapshot = a.publish or src["snapshot"] if src["group"] == "gleif" else a.date.isoformat()
        for part in range(1, a.psc_parts + 1) if src.get("parts") else [0]:
            names = {"date": a.date.isoformat(), "yyyymmdd": f"{a.date:%Y%m%d}"}
            names.update(part=part, parts=a.psc_parts, publish=snapshot)
            url, target = src["url"].format(**names), raw / src["file"].format(**names)
            if not target.exists():
                download(url, target)
            digest = sha256(target)
            print(f"{target.relative_to(raw)}: {target.stat().st_size:,} bytes, sha256 {digest}")
            if src["sha256"] and snapshot == src["snapshot"] and digest != src["sha256"]:
                sys.exit(f"fetch.py: {target} is not the pinned file (sha256 {src['sha256']})")
            provenance.append(
                {
                    "name": src["name"],
                    "url": url,
                    "licence": src["licence"],
                    "snapshot": snapshot,
                    "sha256": digest,
                    "bytes": target.stat().st_size,
                    "checked": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                }
            )
    (raw / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
