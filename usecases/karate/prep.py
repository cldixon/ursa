"""Write the committed ``sample/`` from the karate club CSVs bundled in the
Python package: ``nodes.parquet`` (``id``, ``club``), ``edges.parquet``
(``src``, ``dst``, one row per friendship) and ``PROVENANCE.md``. The work is
one SQL statement per file, run by ``ursa``; it rebuilds the sample byte for
byte. There is no ``mid`` or ``full``: the club is 34 people.

Usage::

    python3 usecases/karate/prep.py [--ursa PATH]

Standard library only, plus the ``ursa`` binary.
"""

import argparse
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
RAW = REPO / "python" / "ursa" / "datasets" / "data"

SQL = """
COPY (SELECT CAST(id AS BIGINT) AS id, CAST(club AS VARCHAR) AS club
      FROM read_csv('{raw}/karate_nodes.csv') ORDER BY id)
  TO '{out}/nodes.parquet';
COPY (SELECT CAST(src AS BIGINT) AS src, CAST(dst AS BIGINT) AS dst
      FROM read_csv('{raw}/karate_edges.csv') ORDER BY src, dst)
  TO '{out}/edges.parquet';
SELECT (SELECT count(*) FROM '{out}/nodes.parquet') AS members,
       (SELECT count(*) FROM '{out}/edges.parquet') AS friendships;
"""

PROVENANCE = """# Provenance

- Source: Zachary's karate club, W. W. Zachary, "An information flow model for
  conflict and fission in small groups", Journal of Anthropological Research
  33(4), 1977. As distributed with NetworkX (`karate_club_graph`), and bundled
  in this repository at `python/ursa/datasets/data/`.
- Licence: BSD 3-Clause, as distributed with NetworkX.
- Built by `prep.py` from the bundled CSVs; nothing was left out.
- {members} members (`nodes.parquet`: `id`, `club`), {friendships} friendships
  (`edges.parquet`: `src`, `dst`, each friendship once, `src < dst`).
- `club` is the faction each member joined when the club split: `Mr. Hi`
  (the instructor, member 0) or `Officer` (the administrator, member 33).
"""


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--ursa", default=default_ursa())
    ap.add_argument("--out", type=Path, default=HERE / "sample")
    a = ap.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    sql = SQL.format(raw=RAW.as_posix(), out=a.out.resolve().as_posix())
    p = subprocess.run(
        [a.ursa, "--no-init", "--format", "csv", f"--command={sql}"],
        capture_output=True,
        text=True,
    )
    if p.returncode != 0:
        sys.exit(f"prep.py: ursa failed:\n{p.stderr.strip()}")
    members, friendships = p.stdout.strip().splitlines()[-1].split(",")
    (a.out / "PROVENANCE.md").write_text(
        PROVENANCE.format(members=members, friendships=friendships)
    )
    print(f"wrote {a.out}: {members} members, {friendships} friendships")
    return 0


if __name__ == "__main__":
    sys.exit(main())
