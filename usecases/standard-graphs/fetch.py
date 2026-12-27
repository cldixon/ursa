"""Download the files of one or more graphs into the cache, once each.

``--size`` takes names from ``usecase.toml``, comma-separated, or ``laptop``
for every graph a 32 GB laptop is meant to hold. Files go to
``<cache>/raw/<size>/`` under the names their publisher gives them; an
interrupted download continues where it stopped. ``provenance.json`` beside
them has each file's URL, licence, size, SHA-256 and time.

A file whose ``sha256`` in ``usecase.toml`` is empty is reported as ``NOT
PINNED`` with its digest: paste it in, and it is checked from then on. One with
``manual = true`` cannot be downloaded: it is only used if it is there already.

Usage::

    python3 usecases/standard-graphs/fetch.py --size ca-GrQc,email-Eu-core
    python3 usecases/standard-graphs/fetch.py --size laptop

Standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
CACHE = (
    Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser() / HERE.name
)
USER_AGENT = "ursa-usecases (+https://ursagraph.dev)"
RETRIES = 6


def load() -> dict:
    with open(HERE / "usecase.toml", "rb") as f:
        return tomllib.load(f)


def pick(spec: dict, asked: str) -> list[str]:
    """The sizes ``--size`` names; ``laptop`` is every one marked so."""
    names = []
    for name in asked.split(","):
        if name == "laptop":
            names += [k for k, v in spec["sizes"].items() if v.get("laptop")]
        elif name in spec["sizes"]:
            names.append(name)
        else:
            sys.exit(f"unknown size {name}; one of laptop, {', '.join(spec['sizes'])}")
    return list(dict.fromkeys(names))


def sha256(path: Path) -> str:
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def download(url: str, target: Path, page: str) -> None:
    """``url`` to ``target``, through ``target.part``; continues a part file."""
    part = target.with_name(target.name + ".part")
    for attempt in range(1, RETRIES + 1):
        have = part.stat().st_size if part.exists() else 0
        headers = {"User-Agent": USER_AGENT}
        if have:
            headers["Range"] = f"bytes={have}-"
        try:
            request = urllib.request.Request(url, headers=headers)
            with urllib.request.urlopen(request, timeout=120) as resp:
                if have and resp.status != 206:  # the server sent the whole file
                    have = 0
                size = have + int(resp.headers.get("Content-Length") or 0)
                with open(part, "ab" if have else "wb") as f:
                    while block := resp.read(1 << 20):
                        f.write(block)
            if size and part.stat().st_size != size:
                raise OSError(f"got {part.stat().st_size:,} of {size:,} bytes")
            part.rename(target)
            return
        except urllib.error.HTTPError as e:
            if e.code == 416 and have:  # nothing after the part we have: it is whole
                part.rename(target)
                return
            if e.code not in (429, 500, 502, 503, 504) or attempt == RETRIES:
                sys.exit(f"fetch.py: {url}: HTTP {e.code} {e.reason}\n  its page: {page}")
            why = f"HTTP {e.code}"
        except OSError as e:
            if attempt == RETRIES:
                sys.exit(f"fetch.py: {url}: {e}\n  its page: {page}")
            why = str(e)
        wait = min(60, 2**attempt)
        print(f"  {why}; trying again in {wait}s", file=sys.stderr, flush=True)
        time.sleep(wait)


def fetch(sources: list[dict], raw: Path) -> int:
    """Get every source; returns how many have no pinned SHA-256."""
    raw.mkdir(parents=True, exist_ok=True)
    record = raw / "provenance.json"
    done = {p["file"]: p for p in json.loads(record.read_text())} if record.exists() else {}
    loose = 0
    for src in sources:
        name, target = src["file"], raw / src["file"]
        if not target.exists():
            if src["manual"]:
                sys.exit(
                    f"fetch.py: {src['url']} is no longer served. If you have {name},"
                    f" put it in {raw} and run this again\n  its page was: {src['page']}"
                )
            print(f"downloading {src['url']}", flush=True)
            download(src["url"], target, src["page"])
            done.pop(name, None)
        if name not in done:
            done[name] = {
                **{k: src[k] for k in ("file", "url", "licence", "snapshot")},
                "bytes": target.stat().st_size,
                "sha256": sha256(target),
                "fetched": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            }
            record.write_text(json.dumps(list(done.values()), indent=2) + "\n")
        got = done[name]["sha256"]
        if not src["sha256"]:
            loose += 1
            print(f'{name}: {done[name]["bytes"]:,} bytes, NOT PINNED: sha256 = "{got}"')
        elif got != src["sha256"]:
            sys.exit(f"fetch.py: {target} has SHA-256 {got}, expected {src['sha256']}")
        else:
            print(f"{name}: {done[name]['bytes']:,} bytes, SHA-256 as pinned")
    return loose


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", required=True, help="names from usecase.toml, or laptop")
    ap.add_argument("--cache", type=Path, default=CACHE, help=f"default {CACHE}")
    a = ap.parse_args()
    spec, loose = load(), 0
    for size in pick(spec, a.size):
        sources = [s for s in spec["sources"] if s["size"] == size]
        if not sources:
            print(f"{size}: nothing to download, its files are in this repository")
            continue
        print(f"== {size}")
        loose += fetch(sources, a.cache / "raw" / size)
    if loose:
        print(f"{loose} not pinned: paste each line into its [[sources]] in usecase.toml")
    return 0


if __name__ == "__main__":
    sys.exit(main())
