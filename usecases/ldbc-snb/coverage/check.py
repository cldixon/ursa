"""Run every case in gaps.toml and say whether Ursa still behaves as recorded.

A case that no longer does is good news: remove it, and write the query it held
back in its natural form. Each case runs on a fresh database over ``sample/``.
The plan cases are explained, never run, because they run out of memory.

Usage::

    python3 usecases/ldbc-snb/coverage/check.py [--ursa PATH]

Exits 1 if any case changed. Standard library only.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
USECASE = HERE.parent
sys.path.insert(0, str(USECASE.parent / "_runner"))

from usecase import default_ursa, fill  # noqa: E402


def ursa(binary: str, db: Path, sql: str) -> subprocess.CompletedProcess:
    cmd = [binary, "--no-init", str(db), "--format", "json"]
    return subprocess.run(cmd, input=sql, capture_output=True, text=True, timeout=300)


def outcome(binary: str, db: Path, gap: dict) -> tuple[bool, str]:
    if "before" in gap:
        p = ursa(binary, db, gap["before"])
        if p.returncode != 0:
            return False, f"its set-up failed: {p.stderr.strip()[:300]}"
    if "plan" in gap:
        p = ursa(binary, db, "EXPLAIN " + gap["sql"])
        if p.returncode != 0:
            return False, p.stderr.strip()[:300]
        plans = {r["plan_type"]: r["plan"] for r in json.loads(p.stdout)}
        n = plans.get("physical_plan", "").count(gap["plan"])
        return n > 0, f"{gap['plan']} x{n} in the plan"
    p = ursa(binary, db, gap["sql"])
    if p.returncode == 0:
        return False, "it runs now"
    # With --format json an error is JSON; compare its message.
    m = re.search(r'\{"error":.*\}', p.stderr)
    message = json.loads(m.group(0))["error"]["message"] if m else p.stderr.strip()
    return bool(re.search(gap["expect"], message)), message.splitlines()[0][:200]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--ursa", default=default_ursa())
    a = ap.parse_args()
    with open(HERE / "gaps.toml", "rb") as f:
        gaps = tomllib.load(f)["gap"]
    setup = fill((USECASE / "setup.sql").read_text(), USECASE / "sample")
    print(subprocess.check_output([a.ursa, "--version"], text=True).strip())
    changed = []
    for gap in gaps:
        with tempfile.TemporaryDirectory(prefix="ursa-gap-") as work:
            db = Path(work) / "gap.ursa"
            p = ursa(a.ursa, db, setup)
            if p.returncode != 0:
                sys.exit(f"check.py: setup.sql failed:\n{p.stderr.strip()}")
            same, detail = outcome(a.ursa, db, gap)
        print(f"{'as recorded' if same else 'CHANGED':12} {gap['id']}: {detail}", flush=True)
        if not same:
            changed.append(gap["id"])
    print(f"{len(gaps) - len(changed)} of {len(gaps)} as recorded")
    return 1 if changed else 0


if __name__ == "__main__":
    sys.exit(main())
