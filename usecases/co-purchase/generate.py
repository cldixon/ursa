"""Write a GENERATED co-purchase network in the file formats SNAP uses, with
answers planted in it. Nothing in it is a real product, sale or customer.

It exists because the committed sample must be data we may redistribute, and
because a graph we planted has right answers to check against. ``prep.py``
reads these files with the same code that reads SNAP's.

Files written to ``--out``:

- ``amazon0302.txt``, ``amazon0601.txt``: two snapshots as edge lists, with
  SNAP's ``#`` header lines. (SNAP has four; ``prep.py`` takes those it finds.)
- ``amazon-meta.txt``: one record per product, in the layout of SNAP's file:
  ``Id``, ``ASIN``, ``title``, ``group``, ``salesrank``, ``similar``,
  ``categories`` with their paths, ``reviews``.
- ``truth.csv``: per product, the planted ``community``, ``theme``, whether it
  is a planted ``bridge`` and to which community, and whether its shelf is a
  stray one.
- ``truth.json``: the planted counts (what changed between the snapshots, how
  many ``similar`` entries point outside the catalogue, the split of links).

What is planted:

- Communities of 70 to 169 products, each with a theme. Eleven themes sit on
  one store shelf; five are spread over two shelves in different departments
  (gardening books and gardening DVDs), so communities cross the store's
  categories on purpose. 8% of products are on a stray shelf.
- Links mostly inside a community (near neighbours and popular products), and
  about 1% to a random other community.
- One bridge product for every four communities, linked to by 14 products on
  each side.
- June against March: 4% of March's products are gone, a fifth of the
  surviving links are replaced, every surviving product gains links that
  mostly close a triangle, and one new community on a shelf of its own
  (digital photography) appears.

Only ``random.random()`` is drawn from, whose sequence for a seed is the same
on every Python version.

    python3 generate.py --out DIR [--products 2800] [--seed 122]
"""

from __future__ import annotations

import argparse
import csv
import json
import random
from pathlib import Path

# theme: [(group, category path after the root, share of the community)]
THEMES = [
    ("Gardening", [("Book", "Home & Garden", 0.6), ("DVD", "Special Interests", 0.4)]),
    ("Jazz", [("Music", "Jazz", 1.0)]),
    ("Cooking", [("Book", "Cooking, Food & Wine", 1.0)]),
    ("Space Opera", [("Book", "Science Fiction & Fantasy", 0.5), ("DVD", "Science Fiction", 0.5)]),
    ("Picture Books", [("Book", "Children's Books", 1.0)]),
    ("Symphonies", [("Music", "Classical", 1.0)]),
    ("Whodunit", [("Book", "Mystery & Thrillers", 1.0)]),
    ("Yoga", [("Book", "Health, Mind & Body", 0.55), ("Video", "Fitness", 0.45)]),
    ("Programming", [("Book", "Computers & Internet", 1.0)]),
    ("Guitar Rock", [("Music", "Rock", 1.0)]),
    ("City Guides", [("Book", "Travel", 1.0)]),
    ("Civil War", [("Book", "History", 0.65), ("Video", "Documentary", 0.35)]),
    ("Slapstick", [("DVD", "Comedy", 1.0)]),
    ("Theology", [("Book", "Religion & Spirituality", 1.0)]),
    ("Musicals", [("Music", "Soundtracks", 0.5), ("DVD", "Musicals & Performing Arts", 0.5)]),
    ("Investing", [("Book", "Business & Investing", 1.0)]),
]
NEW_THEME = ("Digital Photography", [("Book", "Arts & Photography", 1.0)])
CONTAINER = {"Book": "Subjects", "Music": "Styles", "DVD": "Genres", "Video": "Genres"}
ROOT = {"Book": "Books", "Music": "Music", "DVD": "DVD", "Video": "VHS"}
SNAPSHOTS = {"amazon0302": "March 02 2003", "amazon0601": "June 01 2003"}


class Gen:
    def __init__(self, seed: int) -> None:
        self.random = random.Random(seed).random

    def below(self, n: int) -> int:
        return int(self.random() * n)

    def shuffled(self, n: int) -> list[int]:
        a = list(range(n))
        for i in range(n - 1, 0, -1):
            j = self.below(i + 1)
            a[i], a[j] = a[j], a[i]
        return a


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--products", type=int, default=2800, help="in the March snapshot (about)")
    ap.add_argument("--seed", type=int, default=122)
    a = ap.parse_args()
    g = Gen(a.seed)

    # --- March: communities, shelves, links ---------------------------------
    members: list[list[int]] = []  # community -> products, in popularity order
    comm: list[int] = []
    while len(comm) < a.products:
        size = 70 + g.below(100)
        members.append(list(range(len(comm), len(comm) + size)))
        comm += [len(members) - 1] * size
    n_march, k_march = len(comm), len(members)
    bridges: dict[int, int] = {}  # product -> the other community it joins
    for c in range(0, k_march - 2, 4):
        bridges[members[c][len(members[c]) // 2]] = c + 2

    def near(c: int, i: int) -> int:
        """A product close to position ``i`` in community ``c``."""
        m = members[c]
        step = 1 + g.below(8)
        return m[(i + (step if g.random() < 0.5 else -step)) % len(m)]

    def popular(c: int) -> int:
        m = members[c]
        return m[int(g.random() ** 3 * len(m))]

    position = [0] * n_march
    for m in members:
        for i, p in enumerate(m):
            position[p] = i

    def pick(p: int, k: int) -> int:
        """A new link's target for product ``p``; ``k`` communities exist."""
        r = g.random()
        if r < 0.01:
            other = g.below(k)
            return members[other][g.below(len(members[other]))]
        return near(comm[p], position[p]) if r < 0.65 else popular(comm[p])

    march: dict[int, list[int]] = {}
    for p in range(n_march):
        want = 5 if g.random() < 0.8 else 3 + g.below(2)
        links: list[int] = []
        while len(links) < want:
            t = pick(p, k_march)
            if t != p and t not in links:
                links.append(t)
        march[p] = links
    fixed: set[tuple[int, int]] = set()  # the bridges' own links stay in June
    for b, other in bridges.items():
        for c in (comm[b], other):
            for _ in range(14):
                q = members[c][g.below(len(members[c]))]
                if q != b and q not in bridges and b not in march[q]:
                    march[q][g.below(len(march[q]))] = b
                    fixed.add((q, b))
        targets = [members[comm[b]][1], members[comm[b]][4]]
        targets += [members[other][i] for i in (0, 2, 5)]
        march[b] = targets
        fixed |= {(b, t) for t in targets}

    # --- June: what changed ---------------------------------------------------
    gone = {p for p in range(n_march) if g.random() < 0.04 and p not in bridges}
    gone -= {p for e in fixed for p in e}
    k_june = k_march + 1
    new = list(range(n_march, n_march + 90))
    members.append(new)
    comm += [k_march] * len(new)
    position += list(range(len(new)))
    june: dict[int, list[int]] = {}
    for p in range(n_march):
        if p in gone:
            continue
        links = [t for t in march[p] if t not in gone and ((p, t) in fixed or g.random() >= 0.2)]
        want, tries = min(10, len(march[p]) + 2), 0
        while len(links) < want:
            tries += 1
            t = p
            if g.random() < 0.7 and tries < 50:  # close a triangle
                via = march[p][g.below(len(march[p]))]
                t = march[via][g.below(len(march[via]))]
                # across a bridge is not closing a triangle inside the community
                if comm[t] != comm[p]:
                    t = p
            else:
                t = pick(p, k_june)
            if t != p and t not in gone and t not in links and t not in bridges:
                links.append(t)
        june[p] = links
    for p in new:
        links = []
        while len(links) < 6:
            t = pick(p, k_june)
            if t != p and t not in gone and t not in links and t not in bridges:
                links.append(t)
        june[p] = links

    # Public ids are shuffled, so an id says nothing about its community.
    n = len(comm)
    public = g.shuffled(n)
    asin = [f"G{public[p]:09d}" for p in range(n)]
    a.out.mkdir(parents=True, exist_ok=True)

    edge_sets = {}
    for name, links in (("amazon0302", march), ("amazon0601", june)):
        rows = sorted((public[p], public[t]) for p, ts in links.items() for t in ts)
        nodes = {x for e in rows for x in e}
        edge_sets[name] = set(rows)
        with open(a.out / f"{name}.txt", "w", newline="\n") as f:
            f.write(f"# Directed graph (each unordered pair of nodes is saved once): {name}.txt \n")
            f.write(
                f"# GENERATED by usecases/co-purchase/generate.py, not Amazon data "
                f"(stands for {SNAPSHOTS[name]})\n"
            )
            f.write(f"# Nodes: {len(nodes)} Edges: {len(rows)}\n")
            f.write("# FromNodeId\tToNodeId\n")
            f.writelines(f"{s}\t{d}\n" for s, d in rows)

    # --- the catalogue ----------------------------------------------------------
    themes = [THEMES[c % len(THEMES)] for c in range(k_march)] + [NEW_THEME]
    shelves = [s for _, ss in THEMES for s in ss]
    shelf, stray = {}, set()
    for c, m in enumerate(members):
        for p in m:
            r, acc = g.random(), 0.0
            for s in themes[c][1]:
                acc += s[2]
                if r < acc:
                    break
            if g.random() < 0.08:
                own = {x[:2] for x in themes[c][1]}
                away = [x for x in shelves if x[:2] not in own]
                s = away[g.below(len(away))]
                stray.add(p)
            shelf[p] = s

    by_public = sorted(range(n), key=lambda p: public[p])
    links_in, dangling = 0, 0
    with open(a.out / "amazon-meta.txt", "w", newline="\n") as f:
        f.write("# GENERATED by usecases/co-purchase/generate.py, not Amazon data\n")
        f.write(f"Total items: {n}\n\n")
        for p in by_public:
            f.write(f"Id:   {public[p]}\nASIN: {asin[p]}\n")
            if p in gone:
                f.write("  discontinued product\n\n")
                continue
            group, cat, _ = shelf[p]
            # A store page shows at most five; the bridges' planted links are kept.
            ts = sorted(june[p], key=lambda t: (p, t) not in fixed)[:5]
            similar = [asin[t] for t in ts]
            links_in += len(similar)
            if g.random() < 0.25:
                similar.append(f"X{g.below(10**9):09d}")  # not in the catalogue
                dangling += 1
            rank = 1 + int((position[p] + g.random()) * len(members) * 25)
            f.write(f"  title: Generated {themes[comm[p]][0]} {group} {public[p]:04d}\n")
            f.write(f"  group: {group}\n  salesrank: {rank}\n")
            f.write(f"  similar: {len(similar)}  {'  '.join(similar)}\n")
            code = 1000 + shelves.index(shelf[p]) if shelf[p] in shelves else 999
            paths = [f"{ROOT[group]}[1]|{CONTAINER[group]}[2]|{cat}[{code}]|General[{code}0]"]
            if g.random() < 0.3:
                paths.append(f"[139]|{ROOT[group]}[1]|Formats[3]|Boxed Sets[4]")
            f.write(f"  categories: {len(paths)}\n")
            f.writelines(f"   |{x}\n" for x in paths)
            k = g.below(4)
            stars = [1 + g.below(5) for _ in range(k)]
            avg = round(2 * sum(stars) / k) / 2 if k else 0
            f.write(f"  reviews: total: {k}  downloaded: {k}  avg rating: {avg:g}\n")
            for s in stars:
                f.write(
                    f"    2003-{1 + g.below(5)}-{1 + g.below(28)}  cutomer: GENERATED"
                    f"  rating: {s}  votes:   0  helpful:   0\n"
                )
            f.write("\n")

    with open(a.out / "truth.csv", "w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["id", "community", "theme", "bridge_to", "stray_shelf", "snapshots"])
        for p in by_public:
            when = "march" if p in gone else "june" if p >= n_march else "both"
            w.writerow(
                [
                    public[p],
                    comm[p],
                    themes[comm[p]][0],
                    bridges.get(p, ""),
                    "yes" if p in stray and p not in gone else "",
                    when,
                ]
            )
    m, j = edge_sets.values()
    truth = {
        "generated": True,
        "seed": a.seed,
        "products": n,
        "communities": len(members),
        "bridges": len(bridges),
        "catalogue_links": links_in,
        "similar_outside_catalogue": dangling,
        "products_gone": len(gone),
        "products_new": len(new),
        "march_links": len(m),
        "june_links": len(j),
        "links_kept": len(m & j),
        "links_dropped": len(m - j),
        "links_new": len(j - m),
    }
    (a.out / "truth.json").write_text(json.dumps(truth, indent=2) + "\n")
    print(json.dumps(truth))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
