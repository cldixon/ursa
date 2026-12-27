"""Download one Common Crawl web graph release into the cache, once.

``--size mid`` gets the domain graph's vertices and ranks. Its edges file (6.2
GiB) is left where it is, because ``prep.py`` can read it from there as a stream
and keep only the links of the cut; ``--edges`` downloads it too.
``--size full`` gets the host graph: the ranks file, and two ``*.paths.gz``
listings whose lines name the vertices and edges part files, which are then
downloaded too. ``--listings`` stops after the listings, to see what a full
download would be.

Files go to ``<cache>/raw/<release>/<domain|host>/``, under the names Common
Crawl gives them. An interrupted download continues where it stopped (HTTP
``Range``). ``provenance.json`` beside them records each file's URL, licence,
size, SHA-256 and time. A file with a SHA-256 in ``usecase.toml`` is checked
against it.

Usage::

    python3 usecases/common-crawl/fetch.py --size mid [--release NAME] [--cache DIR]

Standard library only.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
USER_AGENT = "ursa-usecases (+https://ursagraph.dev)"
LEVEL = {"mid": "domain", "full": "host"}
RETRIES = 8


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def download(url: str, target: Path) -> None:
    """``url`` to ``target``, through ``target.part``; continues a part file."""
    target.parent.mkdir(parents=True, exist_ok=True)
    part = target.with_name(target.name + ".part")
    for attempt in range(1, RETRIES + 1):
        have = part.stat().st_size if part.exists() else 0
        headers = {"User-Agent": USER_AGENT}
        if have:
            headers["Range"] = f"bytes={have}-"
        try:
            with urllib.request.urlopen(
                urllib.request.Request(url, headers=headers), timeout=120
            ) as resp:
                if have and resp.status != 206:  # the server sent the whole file
                    have = 0
                size = have + int(resp.headers.get("Content-Length", 0))
                with open(part, "ab" if have else "wb") as f:
                    while block := resp.read(1 << 20):
                        f.write(block)
            if size and part.stat().st_size != size:
                raise OSError(f"got {part.stat().st_size:,} of {size:,} bytes")
            part.rename(target)
            return
        except urllib.error.HTTPError as e:
            if e.code == 416:  # nothing after the part we have: it is whole
                part.rename(target)
                return
            # Common Crawl answers 403 or 503 when asked too fast.
            if e.code not in (403, 429, 500, 502, 503, 504) or attempt == RETRIES:
                sys.exit(f"fetch.py: {url}: HTTP {e.code} {e.reason}")
            why = f"HTTP {e.code}"
        except OSError as e:
            if attempt == RETRIES:
                sys.exit(f"fetch.py: {url}: {e}")
            why = str(e)
        wait = min(60, 2**attempt)
        print(f"  {why}; trying again in {wait}s", file=sys.stderr, flush=True)
        time.sleep(wait)


def main() -> int:
    with open(HERE / "usecase.toml", "rb") as f:
        spec = tomllib.load(f)
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", choices=tuple(LEVEL), default="mid", help="default: mid")
    ap.add_argument("--release", default=spec["release"], help=f"default: {spec['release']}")
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / HERE.name,
        help=f"default ~/.cache/ursa-usecases/{HERE.name}",
    )
    ap.add_argument("--listings", action="store_true", help="full: only the lists of part files")
    ap.add_argument("--edges", action="store_true", help="mid: download the edges file too")
    a = ap.parse_args()
    if not re.fullmatch(r"cc-main-[0-9a-z-]+", a.release):
        ap.error("--release looks like cc-main-2026-oct-nov-dec, without -domain or -host")

    root = a.cache / "raw" / a.release / LEVEL[a.size]
    record = root / "provenance.json"
    done = {p["file"]: p for p in json.loads(record.read_text())} if record.exists() else {}

    def get(url: str, name: str, licence: str, want: str) -> Path:
        target = root / name
        if not target.exists():
            print(f"downloading {url}", flush=True)
            download(url, target)
            done.pop(name, None)
        if name not in done:
            done[name] = {
                "file": name,
                "url": url,
                "licence": licence,
                "release": a.release,
                "bytes": target.stat().st_size,
                "sha256": sha256(target),
                "fetched": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            }
            record.write_text(json.dumps(list(done.values()), indent=2) + "\n")
        got = done[name]["sha256"]
        if want and got != want:
            sys.exit(f"fetch.py: {target} has SHA-256 {got}, expected {want}")
        print(f"{name}: {done[name]['bytes']:,} bytes, sha256 {got}")
        return target

    for src in spec["sources"]:
        if src["size"] != a.size or (a.listings and not src.get("listing")):
            continue
        if src.get("stream") and not a.edges:
            print(f"{src['name']}: not downloaded, prep.py reads it as a stream")
            continue
        url, name = (src[k].replace("{release}", a.release) for k in ("url", "file"))
        # The recorded hashes are the default release's.
        want = src["sha256"] if a.release == spec["release"] else ""
        path = get(url, name, src["licence"], want)
        if not src.get("listing"):
            continue
        host = url.split("/projects/")[0]
        parts = gzip.decompress(path.read_bytes()).decode().split()
        print(f"{name}: {len(parts)} part files")
        if a.listings:
            continue
        for p in parts:
            m = re.fullmatch(r"projects/hyperlinkgraph/[^/]+/host/((?:vertices|edges)/[\w.-]+)", p)
            if not m:
                sys.exit(f"fetch.py: {name} lists a path this script does not know: {p}")
            get(f"{host}/{p}", m[1], src["licence"], "")
    return 0


if __name__ == "__main__":
    sys.exit(main())
