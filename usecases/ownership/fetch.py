"""Download the real sources once into ``<cache>/raw/`` and record where they
came from, for ``prep.py --size mid``. The sample needs none of this.

All three are rebuilt daily, so there is no version to pin in advance: ``--date``
picks the day, and ``<cache>/raw/provenance.json`` records each file's URL, size,
SHA-256 and download time. Copy those into ``usecase.toml`` with the report. A
file that is already there is kept, so one downloaded by hand works too: save it
under the name ``usecase.toml`` gives in ``file``.

Companies House splits its snapshot into numbered parts, and the number
changes: ``--psc-parts`` is the N in ``..._1ofN.zip`` on its download page. It
keeps only the latest day.

OpenSanctions is CC BY-NC 4.0. Commercial use needs a licence from them, so
this script asks for ``--accept-non-commercial`` before it downloads it.

Usage::

    python3 usecases/ownership/fetch.py --date YYYY-MM-DD --psc-parts N \\
        --accept-non-commercial [--cache DIR]

Standard library only. Not run yet: see README.md, "What has been run".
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
USER_AGENT = "ursa-usecases (+https://ursagraph.dev)"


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
    ap.add_argument("--date", type=date.fromisoformat, default=date.today(), help="default: today")
    ap.add_argument("--psc-parts", type=int, required=True, help="how many parts the snapshot has")
    ap.add_argument("--accept-non-commercial", action="store_true")
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "ownership",
        help="default ~/.cache/ursa-usecases/ownership",
    )
    a = ap.parse_args()
    if not a.accept_non_commercial:
        ap.error("OpenSanctions is for non-commercial use only: pass --accept-non-commercial")
    with open(HERE / "usecase.toml", "rb") as f:
        spec = tomllib.load(f)
    raw = a.cache / "raw"
    provenance = []
    for src in spec["sources"]:
        for part in range(1, a.psc_parts + 1) if src.get("parts") else [0]:
            names = {"date": a.date.isoformat(), "yyyymmdd": f"{a.date:%Y%m%d}"}
            names.update(part=part, parts=a.psc_parts)
            url, target = src["url"].format(**names), raw / src["file"].format(**names)
            if not target.exists():
                download(url, target)
            digest = sha256(target)
            print(f"{target.relative_to(raw)}: {target.stat().st_size:,} bytes, sha256 {digest}")
            provenance.append(
                {
                    "name": src["name"],
                    "url": url,
                    "licence": src["licence"],
                    "snapshot": a.date.isoformat(),
                    "sha256": digest,
                    "bytes": target.stat().st_size,
                    "checked": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                }
            )
    (raw / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
