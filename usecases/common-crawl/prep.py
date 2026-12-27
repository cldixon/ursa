"""Turn a web graph in Common Crawl's layout into Parquet, the same files and
columns for every size:

- ``nodes.parquet``: ``id``, ``name`` (reversed, as published:
  ``org.commoncrawl``), ``tld``, ``n_hosts`` (NULL in the host graph);
- ``edges.parquet``: ``src`` links to ``dst``, one row per pair;
- ``ranks.parquet``: Common Crawl's own ranks, ``hc_pos``, ``hc_val``,
  ``pr_pos``, ``pr_val``, ``name``;
- ``top_nodes.parquet`` and ``top_edges.parquet``: the ``--top`` nodes with the
  best harmonic centrality position, with their ranks, and the links among
  them. The map and the exact harmonic centrality run on this cut.

``--size sample`` generates the graph first (``fixture.py``; needs
``networkx`` and ``scipy``) and writes the committed ``sample/`` with its
``PROVENANCE.md``. ``--size mid`` makes the cut of the real domain graph that the
study runs on: the 1,000,000 domains with the best published harmonic centrality
(``--keep N`` for another number) and every link among them. ``--size mid
--whole`` converts the whole domain graph, into ``<cache>/domain``.
``--size full`` converts the host graph.

``mid`` needs the vertices and ranks files ``fetch.py`` downloads. If the edges
file is not beside them, it is read from data.commoncrawl.org as a stream, which
costs its 6.2 GiB of traffic each time and no disk.

The gzipped text goes through one ``ursa`` process per file, which reads it as
a stream: nothing is unpacked to disk, and memory does not grow with the edge
file. For a whole graph, node and link counts are checked against the ones
Common Crawl publishes (``usecase.toml``) and every id against the vertices' own.
For a cut, ``--count`` reads the edges a second time and checks the number of
links in the source, and says how many of them touch the cut.

Ranks computed on a cut are not the published ones; the README says what that
does to the rank check.

Usage::

    python3 usecases/common-crawl/prep.py --size mid [--keep N | --whole] [--count] [--ursa PATH]
    python  usecases/common-crawl/prep.py --size sample

Standard library only (3.11 or later) for ``mid`` and ``full``, plus ``ursa``.
"""

from __future__ import annotations

import argparse
import csv
import gzip
import io
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
LEVEL = {"sample": "domain", "mid": "domain", "full": "host"}
KEEP = 1_000_000
TOP = {"sample": 1000, "mid": 50_000, "full": 50_000}


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def run_ursa(ursa: str, sql: str) -> list[list[str]]:
    p = subprocess.run(
        [ursa, "--no-init", "--format", "csv", f"--command={sql}"], capture_output=True, text=True
    )
    if p.returncode != 0:
        sys.exit(f"prep.py: ursa failed:\n{p.stderr.strip()}\n--- SQL ---\n{sql[:2000]}")
    return list(csv.reader(io.StringIO(p.stdout)))[1:]


def files(raw: Path, level: str, kind: str) -> list[Path]:
    """The vertices or edges file, or the part files a host graph has."""
    single = sorted(raw.glob(f"*-{level}-{kind}.txt.gz"))
    parts = sorted((raw / kind).glob("*.gz"))
    if len(single) + bool(parts) != 1:
        sys.exit(
            f"prep.py: expected one *-{level}-{kind}.txt.gz or a {kind}/ directory of part"
            f" files in {raw}; run fetch.py first"
        )
    for listing in raw.glob(f"*-{level}-{kind}.paths.gz") if parts else ():
        lines = gzip.decompress(listing.read_bytes()).decode().split()
        listed = {line.rsplit("/", 1)[-1] for line in lines}
        if absent := listed - {p.name for p in parts}:
            sys.exit(f"prep.py: {len(absent)} of the {len(listed)} files in {listing} are missing")
    return single or parts


def sql_list(paths: list[Path]) -> str:
    return "[" + ", ".join("'" + p.as_posix().replace("'", "''") + "'" for p in paths) + "]"


def edge_source(raw: Path, level: str, spec: dict, release: str) -> str:
    """The edges as a SQL list: the files on disk, or the domain graph's one
    file at its URL when it was not downloaded."""
    if level == "host" or list(raw.glob(f"*-{level}-edges.txt.gz")) or (raw / "edges").is_dir():
        return sql_list(files(raw, level, "edges"))
    url = next(s["url"] for s in spec["sources"] if s.get("stream"))
    print("the edges file is not in the cache: reading it as a stream", flush=True)
    return f"['{url.replace('{release}', release)}']"


def convert(
    ursa: str, raw: Path, level: str, out: Path, top: int, keep: int | None, edges: str
) -> dict:
    out.mkdir(parents=True, exist_ok=True)
    o = out.as_posix()
    # A name never holds a quote, and a stray one must not swallow lines.
    text = "header => false, delim => '\t', quote => '\x01', compression => 'gzip'"
    ranks = files(raw, level, "ranks")
    n_hosts = "CAST(column_3 AS INT)" if level == "domain" else "CAST(NULL AS INT)"
    best = f" AND TRY_CAST(column_1 AS BIGINT) <= {keep}" if keep else ""
    # In a join of a text file and a cut, the cut comes first: ursa holds the
    # first side in memory when it does not know how many rows a text file has.
    kept, on = (f"'{o}/ranks.parquet' k JOIN", "ON k.name = v.column_2") if keep else ("", "")

    def step(what: str, sql: str) -> None:
        t0 = time.monotonic()
        rows = run_ursa(ursa, sql)
        print(f"{what}: {int(rows[-1][0]):,} rows, {time.monotonic() - t0:.1f}s", flush=True)

    # The header's names start with '#'; read it as data and leave it out.
    step(
        "ranks",
        f"""COPY (SELECT CAST(column_1 AS BIGINT) AS hc_pos, CAST(column_2 AS DOUBLE) AS hc_val,
             CAST(column_3 AS BIGINT) AS pr_pos, CAST(column_4 AS DOUBLE) AS pr_val,
             column_5 AS name
      FROM read_csv({sql_list(ranks)}, {text})
      WHERE column_1 NOT LIKE '#%'{best}) TO '{o}/ranks.parquet'""",
    )
    step(
        "nodes",
        f"""COPY (SELECT CAST(v.column_1 AS BIGINT) AS id, v.column_2 AS name,
             split_part(v.column_2, '.', 1) AS tld, {n_hosts} AS n_hosts
      FROM {kept} read_csv({sql_list(files(raw, level, "vertices"))}, {text}) v {on})
      TO '{o}/nodes.parquet'""",
    )
    links = f"""(SELECT CAST(column_1 AS BIGINT) AS src, CAST(column_2 AS BIGINT) AS dst
      FROM read_csv({edges}, {text})) e"""
    if keep:
        links = f"""'{o}/nodes.parquet' t JOIN (SELECT e.src, e.dst FROM '{o}/nodes.parquet' s
      JOIN {links} ON s.id = e.src) e ON t.id = e.dst"""
    step("edges", f"COPY (SELECT e.src, e.dst FROM {links}) TO '{o}/edges.parquet'")
    step(
        "top nodes",
        f"""COPY (SELECT n.id, n.name, n.tld, r.hc_pos, r.hc_val, r.pr_pos, r.pr_val
      FROM (SELECT * FROM '{o}/ranks.parquet' WHERE hc_pos <= {top}) r
      JOIN '{o}/nodes.parquet' n ON n.name = r.name ORDER BY r.hc_pos)
      TO '{o}/top_nodes.parquet'""",
    )
    step(
        "links among them",
        f"""COPY (SELECT e.src, e.dst FROM '{o}/edges.parquet' e
      JOIN '{o}/top_nodes.parquet' s ON s.id = e.src
      JOIN '{o}/top_nodes.parquet' t ON t.id = e.dst ORDER BY e.src, e.dst)
      TO '{o}/top_edges.parquet'""",
    )
    row = run_ursa(
        ursa,
        f"""SELECT n.nodes, n.lo, n.hi, e.links, e.lo, e.hi, r.ranked, t.top_nodes, l.top_links
FROM (SELECT count(*) AS nodes, min(id) AS lo, max(id) AS hi FROM '{o}/nodes.parquet') n
CROSS JOIN (SELECT count(*) AS links, min(least(src, dst)) AS lo, max(greatest(src, dst)) AS hi
            FROM '{o}/edges.parquet') e
CROSS JOIN (SELECT count(*) AS ranked FROM '{o}/ranks.parquet') r
CROSS JOIN (SELECT count(*) AS top_nodes FROM '{o}/top_nodes.parquet') t
CROSS JOIN (SELECT count(*) AS top_links FROM '{o}/top_edges.parquet') l""",
    )[0]
    keys = ("nodes", "id_lo", "id_hi", "links", "end_lo", "end_hi", "ranked")
    return dict(zip((*keys, "top_nodes", "top_links"), map(int, row), strict=True))


def check(got: dict, want: dict | None, top: int, keep: int | None) -> None:
    """Stop on a graph that is not whole: a missing part file, or the wrong
    release, reads as a smaller graph and not as an error."""
    bad = []
    if keep:
        if got["nodes"] != min(keep, got["ranked"]):
            bad.append(f"{got['nodes']:,} nodes kept, {keep:,} asked for")
    else:
        if (got["id_lo"], got["id_hi"]) != (0, got["nodes"] - 1):
            bad.append(f"ids run {got['id_lo']} to {got['id_hi']}, not 0 to {got['nodes'] - 1}")
        if got["ranked"] != got["nodes"]:
            bad.append(f"{got['ranked']:,} ranked names, {got['nodes']:,} nodes")
        for k in ("nodes", "links") if want else ():
            if got[k] != want[k]:
                bad.append(f"{got[k]:,} {k}, and Common Crawl publishes {want[k]:,}")
    if got["end_lo"] < got["id_lo"] or got["end_hi"] > got["id_hi"]:
        bad.append("an edge names an id that is not in the vertices")
    if got["top_nodes"] != min(top, got["nodes"]):
        bad.append(f"{got['top_nodes']:,} of the top {top:,} names found among the vertices")
    if bad:
        sys.exit("prep.py: this graph is not right:\n  " + "\n  ".join(bad))
    if not want and not keep:
        print("no published counts for this release in usecase.toml: counts not checked")


def count(ursa: str, out: Path, edges: str, kept: int, want: dict | None) -> None:
    """Read the source's edges once more: how many there are, and how many
    start or end in the cut."""
    o, t0 = out.as_posix(), time.monotonic()
    [row] = run_ursa(
        ursa,
        f"""SELECT count(*), count(e.s_id), count(t.id), count(e.s_id + t.id)
FROM '{o}/nodes.parquet' t RIGHT JOIN (
  SELECT e.src, e.dst, s.id AS s_id FROM '{o}/nodes.parquet' s RIGHT JOIN (
    SELECT CAST(column_1 AS BIGINT) AS src, CAST(column_2 AS BIGINT) AS dst
    FROM read_csv({edges}, header => false, delim => '\t', quote => '\x01',
                  compression => 'gzip')) e ON s.id = e.src) e ON t.id = e.dst""",
    )
    links, start, end, both = map(int, row)
    print(f"source: {links:,} links, {time.monotonic() - t0:.1f}s")
    print(f"  start in the cut: {start:,} ({start / links:.2%})")
    print(f"  end in the cut:   {end:,} ({end / links:.2%})")
    print(f"  both (the cut):   {both:,} ({both / links:.2%})")
    if both != kept or (want and links != want["links"]):
        sys.exit(f"prep.py: {kept:,} links were kept; Common Crawl publishes {want}")


PROVENANCE = """# Provenance

**Generated, not crawled.** Every domain here is made up. No name, link, rank
or count in this directory says anything about the real web.

- Made by `prep.py --size sample`, which runs `fixture.py` (seed {seed}) and
  then the same conversion the real release goes through. The names end in
  `.example`, `.test` and `.invalid`, which RFC 2606 reserves, so none of them
  can be a site.
- The layout is Common Crawl's, read from its own tools:
  https://github.com/commoncrawl/cc-webgraph at commit
  `df9cccfcfa25b966a0de712162018e4897ee3727` (Apache 2.0). Vertices are
  `id <tab> reversed name <tab> number of hosts`, edges `from_id <tab> to_id`,
  ranks `#harmonicc_pos #harmonicc_val #pr_pos #pr_val #host_rev #n_hosts`,
  each gzipped.
- The ranks were computed by NetworkX (`harmonic_centrality`, `pagerank` with
  damping 0.85), not by Ursa, and written as Common Crawl writes them:
  harmonic centrality as a 32-bit float, equal scores in id order. That is
  what makes the rank check in the queries a check. The real harmonic ranks
  are an estimate (HyperBall); these are exact.
- {nodes:,} domains, {links:,} links; the cut has {top_nodes:,} domains and
  {top_links:,} links.
- Planted: twelve topics of 100 to 420 domains (the name says which), whose
  links stay in the topic four times in five; six `platform` domains every
  topic links to; a link farm of {farm} `invalid.farm-NNN` domains and their
  `invalid.farm-target`, linked by nobody else; {islands} `island` pairs.
- Licence: the same as this repository. No third-party data is in it.
"""


def main() -> int:
    with open(HERE / "usecase.toml", "rb") as f:
        spec = tomllib.load(f)
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", choices=tuple(LEVEL), required=True)
    ap.add_argument("--release", default=spec["release"], help=f"default: {spec['release']}")
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / HERE.name,
        help=f"default ~/.cache/ursa-usecases/{HERE.name}",
    )
    ap.add_argument("--raw", type=Path, help="read this directory instead of the cache's")
    ap.add_argument("--out", type=Path, help="default: <cache>/<size>, or sample/")
    ap.add_argument("--keep", type=int, help=f"mid: nodes in the cut (default {KEEP})")
    ap.add_argument("--whole", action="store_true", help="mid: every domain, no cut")
    ap.add_argument("--count", action="store_true", help="mid: also count the links cut from")
    ap.add_argument("--top", type=int, help="nodes in the cut (default 50000; sample 1000)")
    ap.add_argument("--ursa", default=default_ursa())
    a = ap.parse_args()
    top, level = a.top or TOP[a.size], LEVEL[a.size]

    if a.size == "sample":
        if a.keep or a.raw or a.whole or a.count:
            ap.error("--keep, --whole, --count and --raw are not for the sample")
        sys.path.insert(0, str(HERE))
        import fixture

        out = (a.out or HERE / "sample").resolve()
        with tempfile.TemporaryDirectory() as tmp:
            raw = fixture.write_release(Path(tmp), level, 1)
            edges = sql_list(files(raw, level, "edges"))
            got = convert(a.ursa, raw, level, out, top, None, edges)
        check(got, None, top, None)
        (out / "PROVENANCE.md").write_text(
            PROVENANCE.format(
                **got, seed=fixture.SEED, farm=fixture.FARM, islands=fixture.ISLAND_PAIRS
            )
        )
    else:
        raw = (a.raw or a.cache / "raw" / a.release / level).resolve()
        keep = a.keep or (KEEP if a.size == "mid" and not a.whole else None)
        out = (a.out or a.cache / ("domain" if a.whole else a.size)).resolve()
        published = spec["published"].get(a.release, {}).get(level) if not a.raw else None
        edges = edge_source(raw, level, spec, a.release)
        got = convert(a.ursa, raw, level, out, top, keep, edges)
        check(got, published, top, keep)
        if a.count and keep:
            count(a.ursa, out, edges, got["links"], published)
    print(f"wrote {out}: {got['nodes']:,} nodes, {got['links']:,} links")
    return 0


if __name__ == "__main__":
    sys.exit(main())
