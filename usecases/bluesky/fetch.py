"""Put the two Bluesky follow files where ``prep.py`` reads them.

They cannot be downloaded by a script: ICPSR gives them out under its terms of
use. This links the copy you have (``--from``, the directory that
``benchmarks/bluesky_cloud/run.py`` takes as ``--data``) into ``<cache>/raw``,
or checks that they are there, and writes ``<cache>/raw/provenance.json`` with
each file's size and SHA-256. Nothing goes into the repository. The sample
needs none of it: it is generated.

    python3 usecases/bluesky/fetch.py --from ~/Downloads/ICPSR_300499-V1.1 [--cache DIR]

Standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
import time
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent


def sha256(path: Path) -> str:
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--from", dest="source", type=Path, help="the directory you have them in")
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "bluesky",
        help="default ~/.cache/ursa-usecases/bluesky",
    )
    a = ap.parse_args()
    with open(HERE / "usecase.toml", "rb") as f:
        sources = [s for s in tomllib.load(f)["sources"] if s.get("manual")]
    raw = a.cache / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    provenance, bad = [], []
    for src in sources:
        target = raw / src["file"]
        if a.source and not target.exists():
            mine = a.source.expanduser().resolve() / src["file"]
            if mine.exists():
                target.symlink_to(mine)
        if not target.exists():
            bad.append(f"no {src['file']} in {a.source or raw}; README.md says where it comes from")
            continue
        digest = sha256(target)
        pinned = src["sha256"]
        state = "NOT PINNED" if not pinned else "ok" if digest == pinned else "MISMATCH"
        print(f"{src['file']}: {target.stat().st_size:,} bytes, sha256 {digest} {state}")
        if state == "MISMATCH":
            bad.append(f"{target}: sha256 {digest}, expected {pinned}")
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
    if provenance:
        (raw / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
    for b in bad:
        print(f"fetch.py: {b}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
