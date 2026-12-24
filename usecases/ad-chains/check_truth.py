"""Check ``expected/`` on the sample against the answers planted in it.

``sample/truth.json`` holds what ``fixture.py`` built, before it wrote any
messy text: which AD supersedes which, the true models of each AD and
aircraft, and each aircraft's company. This script works out every answer
again from that, in plain Python, without Ursa, ``normalize.py`` or
``prep.py``, and compares.

For query 09 the planted families are the groups left when the ADs that name
models of two families (``bridging_ads``) are taken out: Leiden should find
those, with each bridging AD placed in one of them.

Usage::

    python3 usecases/ad-chains/check_truth.py

Standard library only.
"""

from __future__ import annotations

import csv
import json
import sys
from collections import Counter, defaultdict
from itertools import pairwise
from pathlib import Path

HERE = Path(__file__).resolve().parent


def expected(name: str) -> list[dict]:
    with open(HERE / "expected" / f"{name}.csv", newline="") as f:
        return list(csv.DictReader(f))


def steps_back(older: dict[str, set[str]], start: str) -> dict[str, int]:
    """Every AD behind ``start``, with the fewest steps to it."""
    dist, frontier = {start: 0}, [start]
    while frontier:
        reached = []
        for ad in frontier:
            for o in older[ad]:
                if o not in dist:
                    dist[o] = dist[ad] + 1
                    reached.append(o)
        frontier = reached
    del dist[start]
    return dist


def groups(applies_to: dict[str, list[str]]) -> list[set[str]]:
    """The ADs in connected groups, two ADs joined when they share a model."""
    out: list[tuple[set[str], set[str]]] = []  # ADs, models
    for ad, models in applies_to.items():
        ads, names = {ad}, set(models)
        rest = []
        for g in out:
            if g[1] & names:
                ads |= g[0]
                names |= g[1]
            else:
                rest.append(g)
        out = [*rest, (ads, names)]
    return [ads for ads, _ in out]


def main() -> int:
    t = json.loads((HERE / "sample" / "truth.json").read_text())
    older: dict[str, set[str]] = defaultdict(set)
    newer: dict[str, set[str]] = defaultdict(set)
    for new, old in t["supersedes"]:
        older[new].add(old)
        newer[old].add(new)
    ads = set(t["applies_to"])
    in_force = {a for a in ads if not newer[a]}
    behind = {a: steps_back(older, a) for a in in_force}
    results = []

    def check(name: str, want: object, got: object) -> None:
        results.append(want == got)
        print(f"{'ok  ' if want == got else 'FAIL'} {name}")
        if want != got:
            print(f"     want {str(want)[:300]}\n     got  {str(got)[:300]}")

    check("the planted list of ADs in force", sorted(in_force), t["in_force"])
    status = {
        "superseded by an AD the data does not have": sum(
            bool(newer[a]) and not newer[a] & ads for a in ads
        ),
        "superseded": sum(bool(newer[a] & ads) for a in ads),
        "in force, the end of a chain": sum(bool(older[a]) for a in in_force),
        "in force, never part of a chain": sum(not older[a] for a in in_force),
    }
    check("01 counts", status, {r["status"]: int(r["ads"]) for r in expected("01-in-force")})

    ends = [(a, len(b), max(b.values()), min(b)) for a, b in behind.items() if b]
    ends.sort(key=lambda e: (-e[1], -e[2], e[0]))
    got = [
        (r["ad"], int(r["earlier_ads"]), int(r["steps_back"]), r["oldest"])
        for r in expected("02-chain-ends")
    ]
    check("02 chain ends", ends[:25], got)
    check("the chosen AD has the most history", ends[0][0], t["chosen_ad"])

    history = sorted((d, a) for a, d in behind[t["chosen_ad"]].items())
    check("03 history", history, [(int(r["steps_back"]), r["ad"]) for r in expected("03-history")])
    line = [r["ad"] for r in expected("04-line-to-first")]
    line.append(expected("04-line-to-first")[-1]["replaced"])
    first = min(behind[t["chosen_ad"]])
    check("04 ends", (t["chosen_ad"], first), (line[0], line[-1]))
    check("04 length", behind[t["chosen_ad"]][first], len(line) - 1)
    check(
        "04 every step is planted",
        True,
        all(old in older[new] for new, old in pairwise(line)),
    )

    names = defaultdict(set)  # model -> ADs in force that name it
    for ad in in_force:
        for m in t["applies_to"][ad]:
            names[m].add(ad)
    sizes = Counter(t["aircraft_company"].values())
    check("the chosen operator is the largest", max(sizes, key=sizes.get), t["chosen_operator"])
    mine = [n for n, c in t["aircraft_company"].items() if c == t["chosen_operator"]]
    exposure = sorted((n, ad) for n in mine for ad in names[t["aircraft_model"][n]])
    rows = expected("05-fleet-exposure")
    check(f"05 exposure ({len(exposure)} rows)", exposure, [(r["aircraft"], r["ad"]) for r in rows])
    check(
        "05 models",
        {n: t["aircraft_model"][n] for n in mine},
        {r["aircraft"]: r["model"] for r in rows},
    )

    on_fleet = {ad for _, ad in exposure}
    nearest: dict[str, int] = {}
    for ad in on_fleet:
        for old, d in behind[ad].items():
            nearest[old] = min(d, nearest.get(old, d))
    rows = expected("06-records-to-keep")
    check(
        "06 records",
        sorted(nearest.items()),
        [(r["earlier_ad"], int(r["steps_back"])) for r in rows],
    )
    check(
        "06 covered by",
        True,
        all(behind[r["now_covered_by"]].get(r["earlier_ad"]) == int(r["steps_back"]) for r in rows),
    )

    fleet = Counter(t["aircraft_model"].values())
    models = sorted(((m, len(a), fleet[m]) for m, a in names.items()), key=lambda x: (-x[1], x[0]))
    got = [(r["model"], int(r["ads_in_force"]), int(r["aircraft"])) for r in expected("07-models")]
    check("07 models", models[:20], got)

    deepest = max(max(b.values(), default=0) for b in behind.values())
    chain = expected("08-longest-chain")
    check("08 length (no AD has two ways back to another)", deepest, len(chain))
    check("08 every step is planted", True, all(r["replaced"] in older[r["ad"]] for r in chain))

    want = {min(g): len(g) for g in groups(t["applies_to"]) if len(g) > 1}
    got = Counter()
    rows = expected("09-families")
    for r in rows:
        got[r["group_id"]] += int(r["ads"])
    check(f"09 the {len(want)} groups and their sizes", want, dict(got))
    bridging = set(t["bridging_ads"])
    apart = groups({ad: m for ad, m in t["applies_to"].items() if ad not in bridging})
    apart = {min(g): len(g) for g in apart if len(g) > 1}
    found = {r["first_ad"]: int(r["ads"]) for r in rows}
    check(f"09 the {len(apart)} planted families", sorted(apart), sorted(found))
    extra = [found[f] - n for f, n in apart.items() if f in found]
    check("09 each bridging AD in one family", (len(bridging), True), (sum(extra), min(extra) >= 0))

    left = expected("11-left-over")
    links = sorted(r["text"].split()[0] for r in left if r["what"] == "link")
    check("11 rejected links", sorted(t["rejected_links"]), links)
    unmatched = sum(int(r["uses"]) for r in left if r["why"] == "unmatched")
    check("11 unmatched ADs", len(t["unmatched_ads"]), unmatched)
    print(f"{sum(results)} of {len(results)} checks passed")
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
