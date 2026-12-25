"""Answer the study's questions on the real cut in full, check them without
Ursa, and write both down as a Markdown report.

``run.py`` times each query and keeps the first rows of its answer; this keeps
the whole answer. SciPy and NumPy then work out the main results again from the
same Parquet files: the counts, PageRank, its overlap and rank correlation with
the PageRank Common Crawl publishes, and the reach of each site.

The names in ``07-propped-up`` are left out of the report: a low score there is
a reason to look at a domain, and a list in a repository reads as a verdict.

Usage (needs ``numpy``, ``scipy`` and ``pyarrow``)::

    python compare/cut.py --data ~/.cache/ursa-usecases/common-crawl/mid --out report.md
"""

from __future__ import annotations

import argparse
import csv
import io
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
import pyarrow.parquet as pq
from scipy.sparse import csr_matrix
from scipy.sparse.csgraph import connected_components

HERE = Path(__file__).resolve().parent.parent
SITES = ("org.wikipedia", "com.github", "uk.co.bbc", "com.nytimes", "org.arxiv", "org.commoncrawl")
# A site with no links out in the crawl reaches nothing, and still gets a row.
REACH = """SELECT d.name, coalesce(sum(r.n) FILTER (WHERE r.distance = 1), 0) AS linked,
  coalesce(sum(r.n) FILTER (WHERE r.distance <= 2), 0) AS within_two,
  coalesce(sum(r.n), 0) AS within_three
FROM (SELECT id, name FROM domains WHERE name IN ({names})) d
LEFT JOIN (SELECT seed, distance, count(*) AS n
      FROM hop(web, seeds => (SELECT id FROM domains WHERE name IN ({names})), steps => 3)
      GROUP BY seed, distance) r ON d.id = r.seed
GROUP BY d.name ORDER BY d.name"""


def ursa(binary: str, db: Path, sql: str) -> list[dict]:
    p = subprocess.run(
        [binary, "--no-init", "-q", str(db), "--format", "csv", f"--command={sql}"],
        capture_output=True,
        text=True,
    )
    if p.returncode:
        sys.exit(f"cut.py: ursa failed:\n{p.stderr.strip()}")
    return list(csv.DictReader(io.StringIO(p.stdout)))


def markdown(rows: list[dict]) -> list[str]:
    cols = list(rows[0])
    return [
        "| " + " | ".join(cols) + " |",
        "|" + "---|" * len(cols),
        *("| " + " | ".join(r[c] for c in cols) + " |" for r in rows),
    ]


def load(data: Path) -> tuple[np.ndarray, csr_matrix]:
    """The ids in order, and the links as a matrix from source to target."""
    ids = np.sort(pq.read_table(data / "nodes.parquet", columns=["id"])["id"].to_numpy())
    ends = []
    for col in ("src", "dst"):  # one column at a time, in batches, to stay small
        f = pq.ParquetFile(data / "edges.parquet")
        parts = [
            np.searchsorted(ids, b.column(0).to_numpy()).astype(np.int32)
            for b in f.iter_batches(batch_size=1 << 22, columns=[col])
        ]
        ends.append(np.concatenate(parts))
    ones = np.ones(len(ends[0]), dtype=np.float32)
    return ids, csr_matrix((ones, tuple(ends)), shape=(len(ids), len(ids)))


def pagerank(m: csr_matrix) -> np.ndarray:
    """Damping 0.85; what dangling domains hold is spread over every node."""
    n, out = m.shape[0], np.diff(m.indptr)
    back = m.T.tocsr()
    m.data = np.empty(0, dtype=np.float32)  # only its pattern is needed from here on
    back = back.astype(np.float64)  # once here, or SciPy does it at every product
    rank = np.full(n, 1 / n)
    share = np.divide(1.0, out, out=np.zeros(n), where=out > 0)
    for _ in range(1000):
        new = 0.85 * (back @ (rank * share) + rank[out == 0].sum() / n) + 0.15 / n
        done = np.abs(new - rank).sum() < 1e-12
        rank = new
        if done:
            break
    return rank


def reach(m: csr_matrix, start: int) -> list[int]:
    seen = np.zeros(m.shape[0], dtype=bool)
    seen[start] = True
    frontier, out = np.array([start]), []
    for _ in range(3):
        hit = np.zeros(m.shape[0], dtype=bool)
        for v in frontier:
            hit[m.indices[m.indptr[v] : m.indptr[v + 1]]] = True
        frontier = np.flatnonzero(hit & ~seen)
        seen |= hit
        out.append(int(seen.sum()) - 1)
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--data", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--ursa", default=str(HERE.parent.parent / "target" / "release" / "ursa"))
    a = ap.parse_args()
    data = a.data.expanduser().resolve()
    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    answers, setup = {}, (HERE / "setup.sql").read_text().replace("{data}", data.as_posix())
    with tempfile.TemporaryDirectory(prefix="ursa-cut-") as work:
        db = Path(work) / "cut.ursa"
        subprocess.run([a.ursa, "--no-init", str(db), f"--command={setup}"], check=True)
        # Build the stored index on its own: 01-shape does it with four algorithms
        # waiting, which is close to 4.5 GB of address space on the cut.
        ursa(a.ursa, db, "SELECT max(degree) AS d FROM degree(web, direction => 'in')")
        for q in sorted((HERE / "queries").glob("*.sql")):
            if not q.stem.startswith("09"):
                answers[q.stem] = ursa(a.ursa, db, q.read_text())
                print(f"{q.stem}: {len(answers[q.stem])} rows", flush=True)
        names = ", ".join(f"'{s}'" for s in SITES)
        answers["reach of well-known sites"] = ursa(a.ursa, db, REACH.format(names=names))
        with open(Path(work) / "pr.csv", "w") as f:
            sql = "SELECT id, pagerank FROM pagerank(web, tol => 1e-12, max_iter => 1000)"
            cmd = [a.ursa, "--no-init", "-q", str(db), "--format", "csv", f"--command={sql}"]
            subprocess.run(cmd, stdout=f, check=True)
        theirs = np.loadtxt(Path(work) / "pr.csv", delimiter=",", skiprows=1)
    theirs = theirs[np.argsort(theirs[:, 0])]

    ids, m = load(data)
    print("graph loaded without ursa", flush=True)
    checks = []
    n_in, n_out = np.bincount(m.indices, minlength=len(ids)), np.diff(m.indptr)
    _, weak = connected_components(m, connection="weak")
    _, strong = connected_components(m, connection="strong")
    weak, strong = np.bincount(weak), np.bincount(strong)
    want = [len(ids), m.nnz, int((n_out == 0).sum()), int((n_in == 0).sum()), int(n_in.max())]
    want += [len(weak), int(weak.max()), len(strong), int(strong.max())]
    got = [int(v) for v in answers["01-shape"][0].values()]
    checks.append(("01: the nine counts", got == want, "equal"))

    t = pq.read_table(data / "nodes.parquet", columns=["id", "name"])
    order = np.argsort(t["id"].to_numpy())
    name = np.array(t["name"].to_pylist(), dtype=object)[order]
    r = pq.read_table(data / "ranks.parquet", columns=["name", "pr_pos", "pr_val"])
    at = {s: i for i, s in enumerate(name)}
    row = np.array([at[s] for s in r["name"].to_pylist()])
    pos = np.empty(len(ids), dtype=np.int64)
    pos[row] = r["pr_pos"].to_numpy()

    rank = pagerank(m)
    worst = float((np.abs(rank - theirs[:, 1]) / rank).max())
    ok = bool((theirs[:, 0] == ids).all()) and worst < 1e-6
    checks.append(("PageRank, every domain", ok, f"worst relative difference {worst:.0e}"))

    ours = np.empty(len(ids), dtype=np.int64)
    ours[np.lexsort((ids, -rank))] = np.arange(1, len(ids) + 1)
    published = np.empty(len(ids), dtype=np.int64)
    published[np.argsort(pos)] = np.arange(1, len(ids) + 1)
    for line in answers["03-pagerank-check"]:
        k = int(line["k"])
        top = published <= k
        both = int((top & (ours <= k)).sum())
        within = np.argsort(np.argsort(ours[top]))
        rho = float(np.corrcoef(within, published[top])[0, 1])
        ok = both == int(line["in_both"]) and abs(rho - float(line["rank_correlation"])) < 2e-5
        checks.append((f"03: top {k:,}", ok, f"{both:,} in both, correlation {rho:.6f}"))

    for line in answers["reach of well-known sites"] + answers["06-reach"]:
        got = [int(line[c]) for c in ("linked", "within_two", "within_three")]
        checks.append((f"reach of {line['name']}", got == reach(m, at[line["name"]]), "equal"))

    for line in answers["07-propped-up"]:
        del line["name"]
    text = [
        "## The web graph from Common Crawl: answers on the cut",
        "",
        f"- Data: `{data}`: {len(ids):,} domains and the {m.nnz:,} links among them",
        f"- {version}",
        "- A cut is not the web: scores and communities are those of this graph only.",
        "- Written by `compare/cut.py`. Names are reversed, as Common Crawl publishes them.",
    ]
    for title, rows in answers.items():
        text += ["", f"### {title}", "", *markdown(rows)]
        if title.startswith("07"):
            text += ["", "Names left out on purpose; run the query to see them."]
    text += ["", "### Checked without Ursa (SciPy and NumPy)", "", "| Check | Result | |"]
    text += ["|---|---|---|"]
    text += [f"| {w} | {'pass' if ok else '**FAIL**'} | {d} |" for w, ok, d in checks]
    a.out.write_text("\n".join(text) + "\n")
    for w, ok, d in checks:
        print("pass" if ok else "FAIL", w, d)
    return 0 if all(ok for _, ok, _ in checks) else 1


if __name__ == "__main__":
    sys.exit(main())
