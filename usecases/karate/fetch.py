"""Check the karate club sources: they ship in this repository, so there is
nothing to download. Each file's SHA-256 is checked against usecase.toml, as a
use case with downloads would check what it fetched.

Usage::

    python3 usecases/karate/fetch.py
"""

import hashlib
import sys
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent


def main() -> int:
    spec = tomllib.loads((HERE / "usecase.toml").read_text())
    bad = 0
    for src in spec["sources"]:
        path = REPO / src["url"]
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        ok = digest == src["sha256"]
        bad += not ok
        print(f"{'ok  ' if ok else 'BAD '} {src['url']}  {digest}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
