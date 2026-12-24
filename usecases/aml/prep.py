"""Build a size's Parquet files from transfer data: the committed ``sample/``
from the generated ledger (``generate.py``), ``mid`` and ``full`` from IBM's
"Transactions for Anti Money Laundering", and ``elliptic`` from the Elliptic
Bitcoin data set. Every size has the same files and columns, so the same
queries run on each.

What it writes:

- ``nodes.parquet``: one row per account: ``id`` (BIGINT), ``bank``,
  ``account``, ``label`` (``illicit``, ``licit`` or ``unknown``). In the IBM
  layout an account is ``illicit`` when it sends or receives a laundering
  transfer. In Elliptic a node is a Bitcoin transaction with its own label.
- ``edges.parquet``: one row per transfer: ``src``, ``dst``, ``tx`` (its row in
  the source file, from 0), ``ts`` (TIMESTAMP), ``paid``, ``paid_currency``,
  ``received``, ``received_currency``, ``format``, ``laundering`` (0 or 1).
- ``truth.parquet``: one row per transfer of a labelled attempt: ``attempt``,
  ``pattern`` (``CYCLE``, ``SCATTER-GATHER``, ...), ``size`` (transfers in the
  attempt), ``tx``, ``decoy`` (1 for the generated look-alikes, which are not
  laundering). From ``*_Patterns.txt``; empty for Elliptic, which has none.

Usage::

    python3 usecases/aml/prep.py --size sample
    python3 usecases/aml/prep.py --size mid  [--set HI-Small]    [--cache DIR]
    python3 usecases/aml/prep.py --size full [--set HI-Large]    [--cache DIR]
    python3 usecases/aml/prep.py --size elliptic                 [--cache DIR]

``--raw DIR`` reads the files from another directory, ``--out DIR`` writes to
another. Standard library only (Python 3.11 or later), plus ``ursa``, which
writes the Parquet files.
"""

from __future__ import annotations

import argparse
import csv
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
sys.path.insert(0, str(HERE))

import generate  # noqa: E402

SEED = 120
# The header of IBM's *_Trans.csv. "Account" is there twice: the sender's,
# then the receiver's.
IBM_HEADER = generate.HEADER.split(",")

# The columns are declared, not inferred: a bank number such as "021" must stay
# text, and read_csv() has no option for that.
COPY = """
CREATE EXTERNAL TABLE nodes (id BIGINT, bank VARCHAR, account VARCHAR, label VARCHAR)
  STORED AS CSV LOCATION '{work}/nodes.csv' OPTIONS ('format.has_header' 'true');
CREATE EXTERNAL TABLE edges (src BIGINT, dst BIGINT, tx BIGINT, ts TIMESTAMP, paid DOUBLE,
    paid_currency VARCHAR, received DOUBLE, received_currency VARCHAR, format VARCHAR,
    laundering INTEGER)
  STORED AS CSV LOCATION '{work}/edges.csv' OPTIONS ('format.has_header' 'true');
CREATE EXTERNAL TABLE truth (attempt BIGINT, pattern VARCHAR, size BIGINT, tx BIGINT,
    decoy INTEGER)
  STORED AS CSV LOCATION '{work}/truth.csv' OPTIONS ('format.has_header' 'true');
COPY (SELECT * FROM nodes ORDER BY id) TO '{out}/nodes.parquet';
COPY (SELECT * FROM edges ORDER BY tx) TO '{out}/edges.parquet';
COPY (SELECT * FROM truth ORDER BY attempt, tx) TO '{out}/truth.parquet';
"""


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def writer(path: Path, header: str):
    f = open(path, "w", newline="")  # noqa: SIM115  (the caller closes it)
    w = csv.writer(f, lineterminator="\n")
    w.writerow(header.split(","))
    return f, w


NODES = "id,bank,account,label"
EDGES = "src,dst,tx,ts,paid,paid_currency,received,received_currency,format,laundering"
TRUTH = "attempt,pattern,size,tx,decoy"


# --- IBM's layout --------------------------------------------------------------


def read_blocks(path: Path) -> list[tuple[str, list[str]]]:
    """The attempts of a ``*_Patterns.txt`` file: ``(type, its rows)``. Each is
    a block between ``BEGIN <...> - <TYPE>[: note]`` and ``END <...>``."""
    blocks: list[tuple[str, list[str]]] = []
    kind = None
    for n, line in enumerate(path.read_text().splitlines(), 1):
        line = line.strip()
        if line.startswith("BEGIN "):
            kind, rows = line.split(" - ", 1)[1].split(":")[0].strip(), []
        elif line.startswith("END "):
            if kind is None:
                sys.exit(f"prep.py: {path}:{n}: END without BEGIN")
            blocks.append((kind, rows))
            kind = None
        elif line:
            if kind is None or line.count(",") != len(IBM_HEADER) - 1:
                sys.exit(f"prep.py: {path}:{n}: not a transfer inside a block: {line!r}")
            rows.append(line)
    return blocks


def ibm(trans: Path, patterns: Path, decoys: Path | None, work: Path) -> dict:
    """IBM's CSV and pattern file to the three CSVs ``ursa`` reads."""
    blocks = [(k, r, 0) for k, r in read_blocks(patterns)]
    if decoys:
        blocks += [(k, r, 1) for k, r in read_blocks(decoys)]
    # The pattern file repeats whole rows of the transfer file and has no row
    # numbers, so find them by their text. Equal rows are taken in order.
    where: dict[str, list[int]] = {row: [] for _, rows, _ in blocks for row in rows}

    ids: dict[tuple[str, str], int] = {}
    dirty: set[int] = set()
    n = loops = bad = 0
    f, w = writer(work / "edges.csv", EDGES)
    with f, open(trans, newline="") as t:
        header = t.readline().strip()
        if header.split(",") != IBM_HEADER:
            sys.exit(f"prep.py: {trans} has the header {header!r}, expected {generate.HEADER!r}")
        for tx, line in enumerate(t):
            line = line.strip()
            if line in where:
                where[line].append(tx)
            at, fb, fa, tb, ta, received, rc, paid, pc, fmt, isl = line.split(",")
            src = ids.setdefault((fb, fa), len(ids))
            dst = ids.setdefault((tb, ta), len(ids))
            if isl == "1":
                bad += 1
                dirty.update((src, dst))
            loops += src == dst
            ts = f"{at[:4]}-{at[5:7]}-{at[8:10]} {at[11:]}:00"
            w.writerow((src, dst, tx, ts, paid, pc, received, rc, fmt, isl))
            n += 1
    f, w = writer(work / "nodes.csv", NODES)
    with f:
        for (bank, account), i in ids.items():
            w.writerow((i, bank, account, "illicit" if i in dirty else "licit"))
    lost = 0
    f, w = writer(work / "truth.csv", TRUTH)
    with f:
        for attempt, (kind, rows, decoy) in enumerate(blocks, 1):
            for row in rows:
                if where[row]:
                    w.writerow((attempt, kind, len(rows), where[row].pop(0), decoy))
                else:
                    lost += 1
    if lost:
        print(f"prep.py: {lost} rows of the pattern file are not in {trans.name}", file=sys.stderr)
    return {
        "accounts": len(ids),
        "transfers": n,
        "transfers from an account to itself (kept; setup.sql leaves them out)": loops,
        "laundering transfers": bad,
        "labelled attempts": sum(not d for *_, d in blocks),
        "decoys": sum(d for *_, d in blocks),
        "rows of the pattern file not found": lost,
    }


# --- Elliptic ------------------------------------------------------------------


def elliptic(raw: Path, work: Path) -> dict:
    """Elliptic's three CSVs. A node is a Bitcoin transaction, an edge the
    money that flows from one to the next. The data has no times, only a time
    step (1 to 49, about two weeks each) per transaction, so ``ts`` is a
    placeholder date: 2000-01-01 plus the sender's step in days. Amounts are
    not in the data and are NULL. An edge counts as laundering when both of
    its ends are labelled illicit."""
    names = {"1": "illicit", "2": "licit", "unknown": "unknown"}
    label: dict[str, str] = {}
    with open(raw / "elliptic_txs_classes.csv", newline="") as f:
        for r in csv.DictReader(f):
            label[r["txId"]] = names[r["class"]]
    ids: dict[str, int] = {}
    step: dict[str, int] = {}
    out, w = writer(work / "nodes.csv", NODES)
    with out, open(raw / "elliptic_txs_features.csv", newline="") as f:
        # No header: txId, time step, then 165 features, which are not read.
        for line in f:
            tx, at, _ = line.split(",", 2)
            ids[tx] = len(ids)
            step[tx] = int(float(at))
            w.writerow((ids[tx], None, tx, label.get(tx, "unknown")))
    n = bad = 0
    out, w = writer(work / "edges.csv", EDGES)
    with out, open(raw / "elliptic_txs_edgelist.csv", newline="") as f:
        for r in csv.DictReader(f):
            a, b = r["txId1"], r["txId2"]
            isl = int(label.get(a) == label.get(b) == "illicit")
            ts = generate.datetime(2000, 1, 1) + generate.timedelta(days=step[a])
            w.writerow((ids[a], ids[b], n, ts, None, None, None, None, None, isl))
            n += 1
            bad += isl
    writer(work / "truth.csv", TRUTH)[0].close()
    count = {k: sum(v == k for v in label.values()) for k in names.values()}
    return {
        "transactions (nodes)": len(ids),
        **{f"labelled {k}": v for k, v in count.items()},
        "payment flows (edges)": n,
        "flows between two illicit transactions": bad,
    }


def provenance(counts: dict) -> str:
    lines = "\n".join(f"- {k[0].upper() + k[1:]}: {v:,}" for k, v in counts.items())
    return f"""# Provenance

**This data is generated. It is not IBM's data, not Elliptic's, and not real
transfers.** The banks, accounts and amounts are random, and nothing measured
on it says how common laundering is or how well a rule works at a bank.

- Made by `generate.py --seed {SEED}` in this directory, and turned into Parquet by
  `prep.py --size sample`. Python's standard library only; the same seed gives
  the same files.
- The generated CSV has the columns of `HI-Small_Trans.csv` in IBM's
  "Transactions for Anti Money Laundering" data set, so the reader is the one
  `--size mid` uses. The column names were checked against IBM's own reader,
  `format_kaggle_files.py` in https://github.com/IBM/Multi-GNN at commit
  `252b0252afca109d1d216c411c59ff70753b25fc`. No row was copied.
- Licence: the repository's own (MIT or Apache 2.0). No outside data is in it.

{lines}

Files: `nodes.parquet` (accounts), `edges.parquet` (transfers) and
`truth.parquet` (which transfers belong to which planted attempt or decoy).
Columns are described at the top of `prep.py`, the planted shapes at the top of
`generate.py`.
"""


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", choices=("sample", "mid", "full", "elliptic"), default="sample")
    ap.add_argument("--set", help="IBM's set: HI-Small (mid), HI-Large (full), LI-Medium, ...")
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "aml",
        help="default ~/.cache/ursa-usecases/aml",
    )
    ap.add_argument("--raw", type=Path, help="where the source files are (default <cache>/raw)")
    ap.add_argument("--out", type=Path, help="default: sample/ here, else <cache>/<size>")
    ap.add_argument("--ursa", default=default_ursa())
    a = ap.parse_args()

    raw = a.raw or a.cache / "raw"
    out = (a.out or (HERE / "sample" if a.size == "sample" else a.cache / a.size)).resolve()
    out.mkdir(parents=True, exist_ok=True)
    # The CSVs in between are as large as the source: keep them beside it.
    near = None if a.size == "sample" else out.parent
    with tempfile.TemporaryDirectory(prefix="ursa-aml-", dir=near) as tmp:
        work = Path(tmp)
        if a.size == "sample":
            generate.write(generate.build(SEED), work)
            counts = ibm(work / "Trans.csv", work / "Patterns.txt", work / "Decoys.txt", work)
        elif a.size == "elliptic":
            counts = elliptic(raw, work)
        else:
            name = a.set or {"mid": "HI-Small", "full": "HI-Large"}[a.size]
            counts = ibm(raw / f"{name}_Trans.csv", raw / f"{name}_Patterns.txt", None, work)
        sql = COPY.format(work=work.as_posix(), out=out.as_posix())
        p = subprocess.run(
            [a.ursa, "--no-init", "--format", "csv", f"--command={sql}"],
            capture_output=True,
            text=True,
        )
        if p.returncode != 0:
            sys.exit(f"prep.py: ursa failed:\n{p.stderr.strip()}")
    if a.size == "sample":
        (out / "PROVENANCE.md").write_text(provenance(counts))
    for k, v in counts.items():
        print(f"{v:>12,}  {k}")
    print(f"wrote {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
