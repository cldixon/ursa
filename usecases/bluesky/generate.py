"""Write a GENERATED network in the format of the two Bluesky follow files.

The files are the ones ICPSR 300499 has and ``benchmarks/bluesky_cloud`` reads
(``deidentified_follows_edgelist.parquet``: ``from``, ``to``, ``date_followed``;
``deidentified_nodes.csv.gz``). The base is the benchmark's own generator,
``benchmarks/bluesky_cloud/smoke_data.py``: its accounts, its five special ids
and its evenly spread follows, which here are background noise. On top go
planted answers, listed in ``truth.json``:

- four communities, the first two there from the start, C from 2023-12-01 and D
  from 2024-03-01, each with its own share of follows returned and a few
  accounts that most of its members follow;
- the five special ids as bridges, each tied to two communities;
- twenty accounts of community A that all follow each other;
- some follows repeated on a later date, and some accounts following
  themselves, which ``prep.py`` has to leave out.

``--interactions`` also writes a stand-in for ``collect_jetstream.py``'s output:
three groups by follows, of which engagement splits the first in two. No real
account, follow or like is in any of it.

    python3 usecases/bluesky/generate.py --out DIR [--nodes 2400] [--degree 14] [--ursa PATH]
"""

from __future__ import annotations

import argparse
import csv
import datetime as dt
import json
import os
import random
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
BENCH = HERE.parent.parent / "benchmarks" / "bluesky_cloud"
sys.path.insert(0, str(BENCH))

import smoke_data  # noqa: E402

FOLLOWS = "deidentified_follows_edgelist.parquet"
NODES = "deidentified_nodes.csv.gz"
END = dt.date(2024, 7, 1)
# name, share of the accounts, first day, chance that a follow is returned
COMMUNITIES = (
    ("A", 0.35, dt.date(2023, 6, 1), 0.6),
    ("B", 0.25, dt.date(2023, 6, 1), 0.4),
    ("C", 0.20, dt.date(2023, 12, 1), 0.5),
    ("D", 0.15, dt.date(2024, 3, 1), 0.3),
)
BRIDGES = (("A", "B"), ("A", "C"), ("B", "C"), ("A", "D"), ("B", "D"))
CLIQUE = 20
TIES = 25  # of each bridge, with each of its two communities


def run(ursa: str, sql: str) -> None:
    subprocess.run([ursa, "--no-init", "-c", sql], check=True, stdout=subprocess.DEVNULL)


def follows(rng: random.Random, nodes: int, degree: int):
    """Yield the planted (from, to, date) rows, and return the truth at the end."""

    def day(start: dt.date) -> dt.date:
        return start + dt.timedelta(days=rng.randrange((END - start).days))

    members, at = {}, 0
    for name, share, _, _ in COMMUNITIES:
        size = int(nodes * share)
        members[name] = range(at, at + size)
        at += size
    for name, _, start, back in COMMUNITIES:
        ids = members[name]
        for a in ids:
            for _ in range(max(1, int(rng.expovariate(1 / degree)))):
                # A few accounts take most of the follows.
                b = ids[int(len(ids) * rng.random() ** 2.5)]
                if a != b:
                    yield a, b, day(start)
                    if rng.random() < back:
                        yield b, a, day(start)
    starts = {name: start for name, _, start, _ in COMMUNITIES}
    for bridge, pair in zip(smoke_data.SPECIAL, BRIDGES, strict=True):
        for name in pair:
            for b in rng.sample(members[name], TIES):
                yield bridge, b, day(starts[name])
                yield b, bridge, day(starts[name])
    clique = list(members["A"][CLIQUE : 2 * CLIQUE])
    for a in clique:
        for b in clique:
            if a != b:
                yield a, b, day(starts["A"])
    for a in range(30):
        yield a, a, day(starts["A"])  # an account that follows itself
    return {
        "communities": {
            name: {"ids": [members[name][0], members[name][-1]], "from": str(start), "back": back}
            for name, _, start, back in COMMUNITIES
        },
        "bridges": {str(b): list(p) for b, p in zip(smoke_data.SPECIAL, BRIDGES, strict=True)},
        "clique": [clique[0], clique[-1]],
    }


def interactions(rng: random.Random, path: Path) -> dict:
    """Rows as ``collect_jetstream.py`` writes them, over ids of their own."""
    groups = {g: [rng.getrandbits(62) for _ in range(200)] for g in "PQR"}
    base = dt.datetime(2024, 7, 1)

    def when() -> str:
        return (base + dt.timedelta(seconds=rng.randrange(7 * 86400))).isoformat()

    def one(ids: list[int]) -> int:
        return ids[int(len(ids) * rng.random() ** 1.5)]

    with open(path, "w", newline="") as f:
        out = csv.writer(f)
        out.writerow(["src", "dst", "kind", "at"])
        everyone = [i for ids in groups.values() for i in ids]
        for name, ids in groups.items():
            # P follows as one group and engages as two.
            halves = [ids[::2], ids[1::2]] if name == "P" else [ids]
            for a in ids:
                near = next(h for h in halves if a in h)
                for _ in range(8):
                    b = one(ids) if rng.random() < 0.92 else rng.choice(everyone)
                    if a != b:
                        out.writerow([a, b, "follow", when()])
                for kind, n in (("like", 12), ("repost", 3), ("reply", 2)):
                    for _ in range(n):
                        b = one(near) if rng.random() < 0.95 else rng.choice(everyone)
                        if a != b:
                            out.writerow([a, b, kind, when()])
    return {
        "follow_groups": {g: ids for g, ids in groups.items()},
        "engagement_groups": {
            "P1": groups["P"][::2],
            "P2": groups["P"][1::2],
            "Q": groups["Q"],
            "R": groups["R"],
        },
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--nodes", type=int, default=2400)
    ap.add_argument("--degree", type=int, default=14, help="mean planted follows made")
    ap.add_argument("--seed", type=int, default=115)
    ap.add_argument("--interactions", action="store_true")
    ap.add_argument("--ursa", default=os.environ.get("URSA") or shutil.which("ursa") or "ursa")
    a = ap.parse_args()
    rng = random.Random(a.seed)
    a.out.mkdir(parents=True, exist_ok=True)
    noise = a.out / "noise"
    # One background follow an account, by the benchmark's generator.
    subprocess.run(
        [
            *(sys.executable, str(BENCH / "smoke_data.py"), str(noise), "--ursa", a.ursa),
            *("--nodes", str(a.nodes), "--edges", str(a.nodes)),
        ],
        check=True,
    )
    shutil.move(noise / NODES, a.out / NODES)
    planted = a.out / "planted.csv"
    truth: dict = {}

    def rows():
        truth.update((yield from follows(rng, a.nodes, a.degree)))

    with open(planted, "w", newline="") as f:
        out = csv.writer(f)
        out.writerow(["from", "to", "date_followed"])
        out.writerows(rows())
    run(
        a.ursa,
        f"""
        CREATE VIEW planted AS
        SELECT CAST("from" AS BIGINT) AS "from", CAST("to" AS BIGINT) AS "to",
               CAST(date_followed AS DATE) AS date_followed FROM '{planted.as_posix()}';
        COPY (SELECT * FROM (
                SELECT * FROM planted
                UNION ALL SELECT "from", "to", date_followed FROM '{(noise / FOLLOWS).as_posix()}'
                UNION ALL SELECT "from", "to", date_followed + INTERVAL '20 days'
                          FROM planted WHERE ("from" * 31 + "to") % 97 = 0) f
              ORDER BY date_followed, "from", "to")
          TO '{(a.out / FOLLOWS).as_posix()}';""",
    )
    if a.interactions:
        truth["interactions"] = interactions(rng, a.out / "interactions.csv")
    shutil.rmtree(noise)
    planted.unlink()
    (a.out / "truth.json").write_text(json.dumps(truth) + "\n")
    print(f"wrote a GENERATED network to {a.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
