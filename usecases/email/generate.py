"""Write a GENERATED office email network in SNAP's email-Eu-core file formats.

Nobody in it is real, and nothing in it comes from SNAP. It exists because SNAP
states no licence that would allow a committed cut of its files, and because a
made-up network can have answers that are known before any query runs. Those are
written to ``truth.json``:

- **departments**: six groups who mostly write to their own members;
- **brokers**: three people who write to every department and get replies;
- **relay**: A writes to B only after B has last written to C. In the static
  graph A reaches B, C and D; in time order A reaches only B;
- **tie**: P writes to Q and Q to R in the same second, so R is reached only if
  equal times may follow each other;
- **outsiders**: one pair who write only to each other, and one person who
  writes only to themself: in the static file, not in the timed one.

As in SNAP's files, the timed file numbers the same people differently, has no
self-emails, and repeats some rows exactly; the four per-department files
number their people from 0 again.

    python3 usecases/email/generate.py --out DIR

Standard library only; the same seed always writes the same files.
"""

from __future__ import annotations

import argparse
import gzip
import json
import random
from pathlib import Path

SEED = 221
SIZES = (26, 22, 20, 18, 16, 12)  # ordinary members of departments 0 to 5
DAY = 86400
DAYS = 60


def build() -> tuple[dict, dict]:
    rng = random.Random(SEED)
    dept: list[int] = [d for d, n in enumerate(SIZES) for _ in range(n)]
    office = list(range(len(dept)))
    links: set[tuple[int, int]] = set()

    def add(d: int) -> int:
        dept.append(d)
        return len(dept) - 1

    # Colleagues: 30% of ordered pairs in a department, half of them answered.
    # Strangers: 1.2% of the ordered pairs across departments.
    for u in office:
        for v in office:
            if u != v and rng.random() < (0.30 if dept[u] == dept[v] else 0.012):
                links.add((u, v))
                if rng.random() < 0.5:
                    links.add((v, u))

    brokers = [add(d) for d in (0, 2, 4)]
    for b in brokers:
        for d in range(len(SIZES)):
            for v in rng.sample([x for x in office if dept[x] == d], 5):
                links |= {(b, v), (v, b)}

    times: dict[tuple[int, int], list[int]] = {}
    for e in sorted(links):
        n = 1 + min(int(rng.expovariate(0.6)), 9)
        times[e] = [rng.randrange(DAYS * DAY) for _ in range(n)]

    a, b, c, d = (add(3) for _ in range(4))
    p, q, r = (add(2) for _ in range(3))
    planted = {
        (office[0], a): 1 * DAY,
        (a, b): 40 * DAY,
        (b, c): 20 * DAY,  # before A ever wrote to B
        (c, d): 45 * DAY,
        (office[1], p): 2 * DAY,
        (p, q): 30 * DAY,
        (q, r): 30 * DAY,  # the same second
    }
    times |= {e: [t] for e, t in planted.items()}
    x, y, z = add(1), add(5), add(5)

    static = sorted({*times, (x, y), (y, x), (x, x), (z, z)})
    static += [(u, u) for u in rng.sample(office, 12)]
    timed = [(u, v, t) for (u, v), ts in times.items() for t in ts]
    timed += rng.sample(timed, 15)  # exact repeats

    # The timed file's own numbers. P must sort after Q, so that the row of the
    # second email of the tie comes first in a file ordered by time.
    everyone = sorted({n for u, v, _ in timed for n in (u, v)})
    number = dict(zip(everyone, rng.sample(range(len(everyone)), len(everyone)), strict=True))
    if number[p] < number[q]:
        number[p], number[q] = number[q], number[p]
    out = sorted((t, number[u], number[v]) for u, v, t in timed)

    inside = {}
    for k in range(4):
        rows = [(t, u, v) for u, v, t in timed if dept[u] == dept[v] == k]
        who = sorted({n for _, u, v in rows for n in (u, v)})
        own = dict(zip(who, rng.sample(range(len(who)), len(who)), strict=True))
        inside[k + 1] = sorted((t, own[u], own[v]) for t, u, v in rows)

    files = {
        "email-Eu-core.txt": [f"{u} {v}" for u, v in static],
        "email-Eu-core-department-labels.txt": [f"{u} {k}" for u, k in enumerate(dept)],
        "email-Eu-core-temporal.txt": [f"{u} {v} {t}" for t, u, v in out],
    }
    for k, rows in inside.items():
        files[f"email-Eu-core-temporal-Dept{k}.txt"] = [f"{u} {v} {t}" for t, u, v in rows]
    truth = {
        "seed": SEED,
        "people": len(dept),
        "departments": len(SIZES),
        "static_links": len(static),
        "self_emails": sum(u == v for u, v in static),
        "timed_people": len(everyone),
        "timed_emails": len(out),
        "brokers": brokers,
        "outsiders": [x, y, z],
        "relay_timed_ids": {k: number[v] for k, v in zip("ABCD", (a, b, c, d), strict=True)},
        "relay_reached_static": 3,
        "relay_reached_in_time": 1,
        "tie_timed_ids": {k: number[v] for k, v in zip("PQR", (p, q, r), strict=True)},
        "tie_second": 30 * DAY,
    }
    return files, truth


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out", type=Path, required=True)
    a = ap.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    files, truth = build()
    for name, rows in files.items():
        with (
            open(a.out / f"{name}.gz", "wb") as raw,
            gzip.GzipFile(fileobj=raw, mode="wb", mtime=0) as f,
        ):
            f.write(("\n".join(rows) + "\n").encode())
    (a.out / "truth.json").write_text(json.dumps(truth, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
