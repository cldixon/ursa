"""Write a made-up web graph in the file layout of a Common Crawl web graph
release, with a known answer: planted communities, a planted link farm, and a
ranks file computed by NetworkX, not by Ursa.

Nothing here is real. The names end in the reserved top-level domains
``.example``, ``.test`` and ``.invalid`` (RFC 2606), so none can be a site. The
shape imitates the published statistics of the real domain graph in kind
(most domains link nowhere, a few are linked by very many), not in number.

What is planted:

- twelve topics. A site's links go to its own topic four times in five;
- six ``platform`` domains that sites of every topic link to, like the script
  and font hosts at the top of the real ranking;
- a link farm: ``invalid.farm-target`` and the ``invalid.farm-NNN`` domains
  that exist to link to it. No other domain links to any of them;
- 25 ``island`` pairs that link only to each other.

``--level domain`` writes one vertices file, one edges file and one ranks file.
``--level host`` writes the same graph the way host graphs are published: many
``part-*`` files, found through ``*.paths.gz`` listings, and no host counts.

Usage (needs ``networkx`` and ``scipy``, for the ranks)::

    python fixture.py --out DIR [--level domain|host] [--parts 4]
"""

from __future__ import annotations

import argparse
import gzip
import random
import struct
import sys
from pathlib import Path

SEED = 119
RELEASE = "fixture-web"
# topic: (top-level domain, number of domains)
TOPICS = {
    "books": ("example", 420),
    "travel": ("example", 380),
    "cooking": ("example", 340),
    "gardens": ("example", 300),
    "maps": ("example", 260),
    "trains": ("test", 300),
    "chess": ("test", 260),
    "astronomy": ("test", 220),
    "music": ("test", 180),
    "weather": ("invalid", 160),
    "pottery": ("invalid", 130),
    "kites": ("invalid", 100),
}
PLATFORMS = 6
FARM = 120
ISLAND_PAIRS = 25
LINKING_SHARE = 0.37  # the rest link nowhere ("dangling")
OWN_TOPIC = 0.8


def java_number(value: float, single: bool = False) -> str:
    """``value`` as Java prints a float or double, the way the ranks files do:
    ``3.0531024E7``, ``0.0147``, ``4.180816885003307E-6``."""
    digits = repr(value)
    if single:
        value = struct.unpack("f", struct.pack("f", value))[0]
        digits = next(
            s
            for s in (f"{value:.{p}g}" for p in range(1, 10))
            if struct.unpack("f", struct.pack("f", float(s)))[0] == value
        )
    if value == 0:
        return "0.0"
    shortest = float(digits)
    if 1e-3 <= abs(shortest) < 1e7:
        return repr(shortest)
    significant = len(digits.lower().split("e")[0].replace(".", "").strip("0"))
    mantissa, _, exponent = f"{shortest:.{max(significant - 1, 1)}e}".partition("e")
    return f"{mantissa}E{int(exponent)}"


def build() -> tuple[list[str], list[tuple[int, int]], list[int]]:
    """Reversed names in C-locale order (a node's id is its line, from 0), the
    links sorted by source then target, and a number of hosts per domain."""
    rng = random.Random(SEED)
    topic_sites = {
        topic: [f"{tld}.{topic}-{i:03}" for i in range(n)] for topic, (tld, n) in TOPICS.items()
    }
    platforms = [f"example.platform-{i}" for i in range(PLATFORMS)]
    farm = [f"invalid.farm-{i:03}" for i in range(FARM)]
    target = "invalid.farm-target"
    islands = [f"test.island-{i:02}{side}" for i in range(ISLAND_PAIRS) for side in "ab"]

    # How likely each site is to be linked: a power law over a random order.
    order, weights = {}, {}
    for topic, names in topic_sites.items():
        order[topic] = rng.sample(names, len(names))
        weights[topic] = [(k + 3) ** -0.9 for k in range(len(names))]
    everyone = [n for names in order.values() for n in names]
    every_weight = [w for ws in weights.values() for w in ws]

    links: set[tuple[str, str]] = set()
    for topic, names in topic_sites.items():
        for site in names:
            if rng.random() >= LINKING_SHARE:
                continue
            for _ in range(min(250, int(3 + 9 * rng.paretovariate(1.3)))):
                own = rng.random() < OWN_TOPIC
                pool, w = (order[topic], weights[topic]) if own else (everyone, every_weight)
                links.add((site, rng.choices(pool, w)[0]))
            for i, p in enumerate(platforms):
                if rng.random() < 0.6 - 0.08 * i:
                    links.add((site, p))
    for i, p in enumerate(platforms):
        links.add((p, platforms[(i + 1) % PLATFORMS]))
        for site in rng.sample(everyone, 8):
            links.add((p, site))
    for i, f in enumerate(farm):
        links.add((f, target))
        links.add((f, farm[(i + 1) % FARM]))
        links.add((f, rng.choice(platforms)))
    links.add((target, farm[0]))
    for a, b in zip(islands[::2], islands[1::2], strict=True):
        links |= {(a, b), (b, a)}

    names = sorted([*everyone, *platforms, *farm, target, *islands])
    ids = {n: i for i, n in enumerate(names)}
    edges = sorted((ids[a], ids[b]) for a, b in links if a != b)
    hosts = [max(1, int(rng.paretovariate(1.1))) for _ in names]
    return names, edges, hosts


def ranks(n: int, edges: list[tuple[int, int]]) -> tuple[dict[int, float], dict[int, float]]:
    """Harmonic centrality and PageRank as Common Crawl defines them (harmonic
    over the paths that lead to a domain, damping 0.85), by NetworkX."""
    import networkx as nx

    g = nx.DiGraph()
    g.add_nodes_from(range(n))
    g.add_edges_from(edges)
    # NetworkX stops at an L1 change below n * tol.
    return nx.harmonic_centrality(g), nx.pagerank(g, alpha=0.85, tol=1e-15 / n, max_iter=1000)


def positions(score: dict[int, float]) -> dict[int, int]:
    """1 for the highest score; equal scores in id order, as JoinSortRanks does."""
    ordered = sorted(score, key=lambda i: (-score[i], i))
    return {node: pos for pos, node in enumerate(ordered, 1)}


def write_gz(path: Path, lines: list[str]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    # mtime=0 and no file name, so the same graph is the same bytes.
    with open(path, "wb") as raw, gzip.GzipFile("", "wb", fileobj=raw, mtime=0) as f:
        f.write("".join(line + "\n" for line in lines).encode())


def write_parts(root: Path, kind: str, lines: list[str], parts: int) -> None:
    prefix = f"projects/hyperlinkgraph/{RELEASE}/host/{kind}"
    size = -(-len(lines) // parts)
    listing = []
    for p in range(parts):
        name = f"part-{p:05}-fixture.txt.gz"
        write_gz(root / kind / name, lines[p * size : (p + 1) * size])
        listing.append(f"{prefix}/{name}")
    write_gz(root / f"{RELEASE}-host-{kind}.paths.gz", listing)


def write_release(out: Path, level: str, parts: int) -> Path:
    """Write the release under ``out/<release>/<level>/`` and return that path."""
    names, edges, hosts = build()
    hc, pr = ranks(len(names), edges)
    # HyperBall writes 32-bit floats; ties are decided on what is written.
    hc = {i: struct.unpack("f", struct.pack("f", v))[0] for i, v in hc.items()}
    hc_pos, pr_pos = positions(hc), positions(pr)

    root = out / RELEASE / level
    stem = f"{RELEASE}-{level}"
    domain = level == "domain"
    labels = names if domain else [f"{n}.www" for n in names]
    extra = [f"\t{h}" for h in hosts] if domain else [""] * len(names)
    vertices = [f"{i}\t{label}{extra[i]}" for i, label in enumerate(labels)]
    links = [f"{a}\t{b}" for a, b in edges]
    if domain:
        write_gz(root / f"{stem}-vertices.txt.gz", vertices)
        write_gz(root / f"{stem}-edges.txt.gz", links)
    else:
        write_parts(root, "vertices", vertices, parts)
        write_parts(root, "edges", links, parts)
    header = "#harmonicc_pos\t#harmonicc_val\t#pr_pos\t#pr_val\t#host_rev"
    rows = [
        f"{hc_pos[i]}\t{java_number(hc[i], single=True)}\t{pr_pos[i]}\t{java_number(pr[i])}"
        f"\t{labels[i]}{extra[i]}"
        for i in sorted(hc_pos, key=hc_pos.get)
    ]
    write_gz(root / f"{stem}-ranks.txt.gz", [header + ("\t#n_hosts" if domain else ""), *rows])
    print(f"wrote {root}: {len(names):,} {level}s, {len(edges):,} links")
    return root


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--level", choices=("domain", "host"), default="domain")
    ap.add_argument("--parts", type=int, default=4, help="part files, with --level host")
    a = ap.parse_args()
    write_release(a.out, a.level, a.parts)
    return 0


if __name__ == "__main__":
    sys.exit(main())
