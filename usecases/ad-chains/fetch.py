"""Copy the two plane-text tables once into ``<cache>/raw/``, check them, and
record where they came from.

plane-text's bucket has no address in this repository, so say where it is::

    python3 usecases/ad-chains/fetch.py --base https://<public host of the bucket>
    python3 usecases/ad-chains/fetch.py --base s3://<bucket> [--endpoint-url URL]
    python3 usecases/ad-chains/fetch.py --base /path/to/a/local/plane-text/output

or set ``PLANE_TEXT_BASE``. Each source's ``path`` in ``usecase.toml`` is
looked up under it; replace ``<snapshot>`` there first. ``s3://`` runs the
``aws`` command with your own credentials (for Cloudflare R2, give the
account's endpoint with ``--endpoint-url``).

A file already in the cache is not fetched again (``--force`` does). If
``sha256`` is set in ``usecase.toml`` the file must match it; if it is empty
the checksum is printed, to be pinned. ``<cache>/raw/provenance.json`` records
the source, licence, snapshot, checksum and time. Nothing here is committed.

Standard library only (and ``aws`` for ``s3://``).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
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


def copy(source: str, target: Path, endpoint_url: str | None) -> None:
    print(f"fetching {source}", flush=True)
    part = target.with_suffix(".part")
    if source.startswith("s3://"):
        cmd = ["aws", "s3", "cp", source, str(part)]
        if endpoint_url:
            cmd += ["--endpoint-url", endpoint_url]
        if subprocess.run(cmd).returncode != 0:
            sys.exit(f"fetch.py: aws could not copy {source}")
    elif source.startswith(("http://", "https://")):
        req = urllib.request.Request(source, headers={"User-Agent": "ursa-usecases"})
        with urllib.request.urlopen(req, timeout=300) as resp, open(part, "wb") as f:
            shutil.copyfileobj(resp, f, 1 << 20)
    else:
        shutil.copyfile(Path(source).expanduser(), part)
    part.rename(target)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--base", default=os.environ.get("PLANE_TEXT_BASE"))
    ap.add_argument("--endpoint-url", help="for s3:// on something other than AWS")
    ap.add_argument("--force", action="store_true", help="fetch again what is in the cache")
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "ad-chains",
        help="default ~/.cache/ursa-usecases/ad-chains",
    )
    a = ap.parse_args()
    with open(HERE / "usecase.toml", "rb") as f:
        sources = tomllib.load(f)["sources"]
    if not a.base:
        sys.exit("fetch.py: say where plane-text's files are, with --base or PLANE_TEXT_BASE")
    unset = [s["path"] for s in sources if "<" in s["path"]]
    if unset:
        sys.exit(f"fetch.py: fill in the snapshot in usecase.toml first: {', '.join(unset)}")
    raw = a.cache / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    provenance = []
    for s in sources:
        source = f"{a.base.rstrip('/')}/{s['path']}"
        target = raw / s["file"]
        if a.force or not target.exists():
            copy(source, target, a.endpoint_url)
        got = sha256(target)
        if s["sha256"] and got != s["sha256"]:
            sys.exit(f"fetch.py: {target} has SHA-256 {got}, usecase.toml says {s['sha256']}")
        print(f"{s['file']}: sha256 {got}" + ("" if s["sha256"] else " (not pinned yet)"))
        provenance.append(
            {
                "name": s["name"],
                "source": source,
                "licence": s["licence"],
                "snapshot": s["snapshot"],
                "sha256": got,
                "checked": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            }
        )
    (raw / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
