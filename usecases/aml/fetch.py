"""Check that the use case's source files are in the cache, and record them.

Both data sets are on Kaggle, which needs a sign-in, so this script downloads
nothing. Get the files once by hand (or with the ``kaggle`` command and your
own token; README.md has the commands), put them in ``<cache>/raw/``, and run
this. It says which files are missing, checks the SHA-256 of any file that has
one in ``usecase.toml``, and writes ``<cache>/raw/provenance.json``.

Usage::

    python3 usecases/aml/fetch.py [--cache DIR] [--only ibm|elliptic]

The committed sample needs none of this: ``prep.py --size sample`` generates it.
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
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while block := f.read(1 << 20):
            h.update(block)
    return h.hexdigest()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "aml",
        help="default ~/.cache/ursa-usecases/aml",
    )
    ap.add_argument("--only", choices=("ibm", "elliptic"), help="check one data set")
    a = ap.parse_args()
    with open(HERE / "usecase.toml", "rb") as f:
        sources = [s for s in tomllib.load(f)["sources"] if a.only in (None, s["set"])]
    raw = a.cache / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    provenance, missing = [], []
    for src in sources:
        path = raw / src["file"]
        if not path.exists():
            missing.append(src)
            continue
        got = sha256(path)
        want = src.get("sha256")
        state = "no checksum pinned yet" if not want else "ok" if got == want else "MISMATCH"
        print(f"{src['file']}: {path.stat().st_size:,} bytes, sha256 {got} ({state})")
        if state == "MISMATCH":
            sys.exit(f"fetch.py: {path} is not the pinned file; expected {want}")
        provenance.append(
            {
                "name": src["name"],
                "url": src["url"],
                "licence": src["licence"],
                "sha256": got,
                "checked": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            }
        )
    (raw / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
    for src in missing:
        print(f"missing: {raw / src['file']}  from {src['url']}", file=sys.stderr)
    return 1 if missing else 0


if __name__ == "__main__":
    sys.exit(main())
