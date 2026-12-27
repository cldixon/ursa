"""Turn a graph as its publisher writes it into Parquet, the same files and
columns for every graph:

- ``nodes.parquet``: ``id``;
- ``edges.parquet``: ``src``, ``dst``, ``weight`` (1 where the source has none).
  No self-loops and one row per pair, the lightest; an undirected graph has each
  edge both ways;
- ``roots.parquet``: ``n``, ``id``: where the searches start. Root 1 is the one
  Graphalytics sets, or else the node with the most edges out (the lowest id on
  a tie); 2 to 4 are the nodes with edges out whose id has the lowest MD5, which
  is arbitrary and the same everywhere;
- ``params.parquet``: one row: ``name``, ``directed``, ``weighted``, and what was
  left out: ``file_edges``, ``self_loops``, ``repeats``;
- ``coords.parquet``: ``id``, ``lon``, ``lat``, for a road graph only.

Formats: ``snap`` (an edge list with ``#`` lines, tabs or spaces, gzipped),
``dimacs`` (the 9th challenge's ``.gr`` and ``.co``), ``graphalytics`` (``.v``,
``.e`` and ``.properties``, in a directory or a ``.tar.zst``) and ``csv`` (the
small graphs in ``datasets/``; string ids are numbered from 0 in name order).

The text goes through ``ursa``, which reads the gzip as a stream. Counts are
checked against the file's own header and against ``usecase.toml``, so a
truncated download is an error and not a smaller graph.

Usage::

    python3 usecases/standard-graphs/prep.py --size com-Orkut [--cache DIR] [--ursa PATH]
    python  usecases/standard-graphs/prep.py --size sample      # needs networkx

Standard library only, plus ``ursa``; a ``.tar.zst`` needs Python 3.14 or the
``zstd`` program.
"""

from __future__ import annotations

import argparse
import csv
import gzip
import io
import re
import shutil
import subprocess
import sys
import tarfile
import time
from dataclasses import dataclass, field
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
sys.path.insert(0, str(HERE))

from fetch import CACHE, load, pick  # noqa: E402


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def run_ursa(ursa: str, sql: str) -> list[list[str]]:
    p = subprocess.run(
        [ursa, "--no-init", "--format", "csv", f"--command={sql}"], capture_output=True, text=True
    )
    if p.returncode != 0:
        sys.exit(f"ursa failed:\n{p.stderr.strip()}\n--- SQL ---\n{sql[:3000]}")
    return list(csv.reader(io.StringIO(p.stdout)))[1:]


def quoted(path: Path | str) -> str:
    return "'" + str(path).replace("'", "''") + "'"


def lines_of(path: Path) -> str:
    """A text file as a table of whole lines, ``column_1``. ``read_csv`` cannot
    skip comment lines, whose number of fields differs, so no field is split."""
    zipped = ", compression => 'gzip'" if path.suffix == ".gz" else ""
    return f"read_csv({quoted(path)}, header => false, delim => '\x01', quote => '\x02'{zipped})"


def part(n: int, type_: str = "BIGINT", line: str = "column_1") -> str:
    """Field ``n`` of a line separated by single tabs or spaces. The inner cast is
    for a vertex file, whose lines ``read_csv`` takes for numbers."""
    return f"CAST(split_part(replace(CAST({line} AS VARCHAR), '\t', ' '), ' ', {n}) AS {type_})"


@dataclass
class Source:
    """A graph's files as SQL: ``edges`` gives ``src``, ``dst``, ``weight`` for
    every line; ``nodes`` gives ``id``, or is None when only edges say so."""

    edges: str
    nodes: str | None = None
    coords: str | None = None
    directed: bool = True
    weighted: bool = False
    distinct: bool = False  # the publisher says no pair is repeated
    root: int | None = None
    # What the files or usecase.toml say the counts are.
    counts: list[tuple[str, str, int]] = field(default_factory=list)


def head(path: Path, comment: str) -> list[str]:
    """The comment lines a file starts with."""
    out = []
    with gzip.open(path, "rt") if path.suffix == ".gz" else open(path) as f:
        for row in f:
            if not row.startswith(comment):
                break
            out.append(row)
    return out


def snap(path: Path, spec: dict) -> Source:
    src = Source(
        f"SELECT {part(1)} AS src, {part(2)} AS dst, CAST(1 AS DOUBLE) AS weight"
        f" FROM {lines_of(path)} WHERE column_1 NOT LIKE '#%'",
        directed=spec["directed"],
        distinct=spec.get("distinct", False),
    )
    for row in head(path, "#"):
        if m := re.match(r"#\s*Nodes:\s*(\d+)\s+Edges:\s*(\d+)", row):
            src.counts += [("nodes", "its header", int(m[1])), ("edges", "its header", int(m[2]))]
    return src


def dimacs(arcs: Path, coords: Path | None) -> Source:
    size = None
    with gzip.open(arcs, "rt") if arcs.suffix == ".gz" else open(arcs) as f:
        for row in f:
            if m := re.match(r"p sp (\d+) (\d+)", row):
                size = int(m[1]), int(m[2])
            if row.startswith(("p", "a")):
                break
    if not size:
        sys.exit(f"prep.py: {arcs} has no 'p sp <nodes> <arcs>' line")
    return Source(
        f"SELECT {part(2)} AS src, {part(3)} AS dst, {part(4, 'DOUBLE')} AS weight"
        f" FROM {lines_of(arcs)} WHERE column_1 LIKE 'a %'",
        nodes=f"SELECT value AS id FROM generate_series(1, {size[0]})",
        coords=None
        if coords is None
        else f"SELECT {part(2)} AS id, {part(3)} / 1e6 AS lon, {part(4)} / 1e6 AS lat"
        f" FROM {lines_of(coords)} WHERE column_1 LIKE 'v %'",
        weighted=True,
        counts=[("edges", "its 'p' line", size[1])],
    )


def properties(path: Path) -> dict[str, str]:
    """A Graphalytics ``.properties`` file, without the ``graph.<name>.`` prefix."""
    out = {}
    for row in path.read_text().splitlines():
        key, eq, value = row.partition("=")
        if eq and not row.lstrip().startswith("#"):
            out[re.sub(r"^graph\.[^.]+\.", "", key.strip())] = value.strip()
    return out


def graphalytics(directory: Path) -> Source:
    found = sorted(directory.rglob("*.properties"))
    if len(found) != 1:
        sys.exit(f"prep.py: {len(found)} .properties files under {directory}, expected one")
    p, base = properties(found[0]), found[0].parent
    weighted = "edge-properties.names" in p
    root = p.get("bfs.source-vertex") or p.get("sssp.source-vertex")
    return Source(
        f"SELECT {part(1)} AS src, {part(2)} AS dst,"
        f" {part(3, 'DOUBLE') if weighted else 'CAST(1 AS DOUBLE)'} AS weight"
        f" FROM {lines_of(base / p['edge-file'])}",
        nodes=f"SELECT {part(1)} AS id FROM {lines_of(base / p['vertex-file'])}",
        directed=p["directed"] == "true",
        weighted=weighted,
        distinct=True,  # the specification: "Every edge is unique"
        root=int(root) if root else None,
        counts=[
            ("nodes", "its properties file", int(p["meta.vertices"])),
            ("edges", "its properties file", int(p["meta.edges"])),
        ],
    )


def bundled(path: Path) -> Source:
    """``datasets/*.csv``: undirected, each edge once."""
    with open(path, newline="") as f:
        rows = list(csv.DictReader(f))
    names = {r[c] for r in rows for c in ("src", "dst")}
    ids = sorted(names, key=lambda x: (int(x), "") if x.isdigit() else (0, x))
    number = {x: int(x) if x.isdigit() else i for i, x in enumerate(ids)}
    values = ", ".join(f"({number[r['src']]}, {number[r['dst']]})" for r in rows)
    return Source(
        "SELECT CAST(column1 AS BIGINT) AS src, CAST(column2 AS BIGINT) AS dst,"
        f" CAST(1 AS DOUBLE) AS weight FROM (VALUES {values})",
        directed=False,
    )


def unpack(archive: Path, into: Path) -> Path:
    """A ``.tar.zst`` into a directory, once."""
    done = into / ".done"
    if done.exists():
        return into
    into.mkdir(parents=True, exist_ok=True)
    print(f"unpacking {archive}", flush=True)
    try:
        from compression import zstd  # Python 3.14
    except ImportError:
        program = shutil.which("zstd")
        if not program:
            sys.exit("prep.py: a .tar.zst needs Python 3.14 or the zstd program (install zstd)")
        with subprocess.Popen([program, "-dc", str(archive)], stdout=subprocess.PIPE) as p:
            with tarfile.open(fileobj=p.stdout, mode="r|") as tar:
                tar.extractall(into, filter="data")
            while p.stdout.read(1 << 20):  # tar stops at its end mark, zstd has padding left
                pass
        if p.returncode:
            sys.exit(f"prep.py: zstd failed on {archive}")
    else:
        with zstd.open(archive) as z, tarfile.open(fileobj=z, mode="r|") as tar:
            tar.extractall(into, filter="data")
    done.touch()
    return into


def source_for(size: str, spec: dict, raw: Path) -> Source:
    """The files of a size. ``raw`` is where ``fetch.py`` put them."""
    kind, files = spec["format"], [raw / f for f in spec.get("files", [])]
    if kind in ("csv", "graphalytics-here"):
        here = (REPO if kind == "csv" else HERE) / spec["files"][0]
        return bundled(here) if kind == "csv" else graphalytics(here)
    if absent := [str(f) for f in files if not f.exists()]:
        sys.exit(f"prep.py: {', '.join(absent)} not found; run fetch.py --size {size} first")
    if kind == "snap":
        return snap(files[0], spec)
    if kind == "dimacs":
        return dimacs(files[0], files[1] if len(files) > 1 else None)
    return graphalytics(unpack(files[0], raw / "unpacked"))


def convert(ursa: str, name: str, src: Source, out: Path, *, quiet: bool = False) -> dict:
    """Write the Parquet files; returns the counts, all checked."""
    out.mkdir(parents=True, exist_ok=True)

    def step(what: str, sql: str) -> None:
        t0 = time.monotonic()
        run_ursa(ursa, f"COPY ({sql}) TO {quoted(out / what)}")
        if not quiet:
            print(f"  {what}: {time.monotonic() - t0:.1f}s", flush=True)

    raw = out / "raw.parquet"
    step(raw.name, src.edges)
    e = quoted(raw)
    nodes = (
        src.nodes
        or f"SELECT DISTINCT id FROM (SELECT src AS id FROM {e} UNION ALL SELECT dst FROM {e})"
    )
    step("nodes.parquet", f"{nodes} ORDER BY id")
    kept = f"SELECT src, dst, weight FROM {e} WHERE src <> dst"
    if not src.directed:
        kept += f" UNION ALL SELECT dst AS src, src AS dst, weight FROM {e} WHERE src <> dst"
    if not src.distinct:
        kept = (
            f"SELECT src, dst, min(weight) AS weight FROM ({kept})"
            " GROUP BY src, dst ORDER BY src, dst"
        )
    step("edges.parquet", kept)

    n, g = quoted(out / "nodes.parquet"), quoted(out / "edges.parquet")
    file_edges, loops = run_ursa(
        ursa, f"SELECT count(*), count(*) FILTER (WHERE src = dst) FROM {e}"
    )[0]
    nodes_n, distinct_n = run_ursa(ursa, f"SELECT count(*), count(DISTINCT id) FROM {n}")[0]
    edges_n, unknown = run_ursa(
        ursa,
        f"SELECT count(*), count(*) FILTER (WHERE a.id IS NULL OR b.id IS NULL) FROM {g} e"
        f" LEFT JOIN {n} a ON a.id = e.src LEFT JOIN {n} b ON b.id = e.dst",
    )[0]
    got = {
        "nodes": int(nodes_n),
        "file_edges": int(file_edges),
        "self_loops": int(loops),
        "edges": int(edges_n),
    }
    got["repeats"] = (got["file_edges"] - got["self_loops"]) * (1 if src.directed else 2) - got[
        "edges"
    ]
    bad = [
        f"{got[key]:,} {what}, and {who} says {want:,}"
        for what, who, want in src.counts
        for key in ("nodes" if what == "nodes" else "file_edges",)
        if got[key] != want
    ]
    if nodes_n != distinct_n:
        bad.append("a node id is repeated")
    if int(unknown):
        bad.append(f"{int(unknown):,} edges end at an id that is not a node")
    if src.distinct and got["self_loops"]:
        bad.append(f"{got['self_loops']:,} self-loops in a graph that should have none")
    if bad:
        sys.exit(f"prep.py: {name} is not right:\n  " + "\n  ".join(bad))

    degree = f"(SELECT src AS id, count(*) AS d FROM {g} GROUP BY src)"
    first = src.root
    if first is None:
        first = int(run_ursa(ursa, f"SELECT id FROM {degree} ORDER BY d DESC, id LIMIT 1")[0][0])
    step(
        "roots.parquet",
        f"SELECT CAST(1 AS BIGINT) AS n, CAST({first} AS BIGINT) AS id UNION ALL"
        " SELECT CAST(1 + row_number() OVER (ORDER BY h, id) AS BIGINT) AS n, id FROM"
        f" (SELECT id, md5(CAST(id AS VARCHAR)) AS h FROM {degree}"
        f"  WHERE id <> {first} ORDER BY h, id LIMIT 3) ORDER BY n",
    )
    step(
        "params.parquet",
        f"SELECT {quoted(name)} AS name, {src.directed} AS directed, {src.weighted} AS weighted,"
        + ", ".join(
            f" CAST({got[k]} AS BIGINT) AS {k}" for k in ("file_edges", "self_loops", "repeats")
        ),
    )
    if src.coords:
        step("coords.parquet", src.coords)
        placed = int(
            run_ursa(
                ursa,
                f"SELECT count(DISTINCT c.id) FROM {quoted(out / 'coords.parquet')} c"
                f" JOIN {n} n ON n.id = c.id",
            )[0][0]
        )
        if placed != got["nodes"]:
            sys.exit(f"prep.py: {placed:,} of {got['nodes']:,} nodes have coordinates")
    raw.unlink()
    return got


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", required=True, help="names from usecase.toml, or laptop, or sample")
    ap.add_argument("--cache", type=Path, default=CACHE, help=f"default {CACHE}")
    ap.add_argument("--out", type=Path, help="one size only; default <cache>/<size>, or sample/")
    ap.add_argument("--ursa", default=default_ursa())
    a = ap.parse_args()
    spec = load()
    sizes = pick(spec, a.size)
    if a.out and len(sizes) > 1:
        ap.error("--out is for one size")
    for size in sizes:
        about = spec["sizes"][size]
        out = (a.out or (HERE / "sample" if size == "sample" else a.cache / size)).resolve()
        if size == "sample":
            import fixture

            nodes, edges = fixture.generate()
            where = HERE / about["files"][0]
            fixture.write_graphalytics(where, "fixture", nodes, edges, root=1)
        print(f"== {size}", flush=True)
        src = source_for(size, about, (a.cache / "raw" / size).resolve())
        if wrong := about.get("edges_misstated"):
            src.counts = [c for c in src.counts if (c[0], c[2]) != ("edges", wrong)]
        src.counts += [(k, "usecase.toml", about[k]) for k in ("nodes", "edges") if k in about]
        got = convert(a.ursa, size, src, out)
        print(
            f"wrote {out}: {got['nodes']:,} nodes, {got['edges']:,} stored edges"
            f" ({got['file_edges']:,} in the file, {got['self_loops']:,} self-loops and"
            f" {got['repeats']:,} repeats left out)"
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
