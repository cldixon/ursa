"""Build the use case's Parquet tables from LDBC SNB datagen CSV files.

Two layouts are read, told apart by what is in the directory:

- **v1**: Interactive v1 datagen output from the ``csv_merge_foreign``
  serializer (``dynamic/person_0_0.csv``...). The sample is in this layout.
  The ``-longdateformatter`` variants (times as integers) are refused.
- **spark**: BI and Interactive v2 datagen output in the composite-merged-fk
  layout (``initial_snapshot/dynamic/Person/part-*.csv`` or ``.csv.gz``). The
  SF1 and SF10 archives ``fetch.py`` downloads are in this layout. Only the
  initial snapshot is read, not the insert and delete batches.

Every size gets the same tables (``prep.sql``) and a one-row ``params.parquet``
with a value for every query parameter (``prep_params.sql``: a fixed rule).
Where LDBC's own parameters are there, their first line (for BI17 the fifth)
replaces the rule's values: the Interactive v1 files next to the data (``substitution_parameters/``;
not for IC3 and IC14, see ``RULE_ONLY``), and for ``--size mid`` the BI files
``fetch.py`` downloads (see ``BI_PARAMS``). LDBC publishes no Interactive
parameters for the BI data sets, so there the ``ic*`` values are the rule's.

Usage::

    python3 usecases/ldbc-snb/prep.py --size sample          # writes sample/
    python3 usecases/ldbc-snb/prep.py --size mid             # SF10, <cache>/mid
    python3 usecases/ldbc-snb/prep.py --size mid --sf 1      # SF1, <cache>/sf1
    python3 usecases/ldbc-snb/prep.py --size interactive     # LDBC's Interactive v1 SF1
    python3 usecases/ldbc-snb/prep.py --src DIR --out DIR    # any datagen output

Standard library only, plus the ``ursa`` binary, which does all the work.
"""

from __future__ import annotations

import argparse
import csv
import io
import os
import shutil
import subprocess
import sys
from datetime import UTC, datetime, timedelta
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
TABLES = (
    *("person", "message", "forum", "tag", "tagclass", "place", "organisation"),
    *("knows", "likes", "has_member", "has_tag", "has_interest", "study_at", "work_at"),
)
# LDBC's files have no quoting: a quote in a text is only a character. The
# reader needs some quote character, so it gets one no text holds.
NO_QUOTE = "\x01"
# On the official test data LDBC's own first parameters give IC3 no rows and
# IC14 seven paths that all weigh 0, which would test nothing.
RULE_ONLY = (3, 14)
# The sample's most used tag gives BI17 no rows; this one gives five.
SAMPLE_BI17_TAG = "Hamid_Karzai"
# LDBC's files for the BI queries, and our name for each of their columns. Where
# there are variants, "a" is used, except for BI20: at scale factor 1 no line of
# its "a" file that we tried (1 to 15) has an answer, and every "b" line does.
BI_PARAMS = {
    "bi-3": {"tagClass": "bi3_tag_class", "country": "bi3_country"},
    "bi-5": {"tag": "bi5_tag"},
    "bi-7": {"tag": "bi7_tag"},
    "bi-9": {"startDate": "bi9_start", "endDate": "bi9_end"},
    "bi-10a": {
        "personId": "bi10_person",
        "country": "bi10_country",
        "tagClass": "bi10_tag_class",
    },
    "bi-11": {"country": "bi11_country", "startDate": "bi11_start", "endDate": "bi11_end"},
    "bi-14a": {"country1": "bi14_country1", "country2": "bi14_country2"},
    "bi-15a": {
        "person1Id": "bi15_person1",
        "person2Id": "bi15_person2",
        "startDate": "bi15_start",
        "endDate": "bi15_end",
    },
    "bi-17": {"tag": "bi17_tag", "delta": "bi17_hours"},
    "bi-18": {"tag": "bi18_tag"},
    "bi-19a": {"city1Id": "bi19_city1", "city2Id": "bi19_city2"},
    "bi-20b": {"company": "bi20_company", "person2Id": "bi20_person"},
}
# BI17 has no rows for its first three lines at scale factor 1, so it starts at
# the fifth, which has two.
BI_FIRST_LINE = {"bi-17": 5}
BI_TYPES = {"ID": "BIGINT", "INT": "INT", "DATE": "TIMESTAMP", "STRING": "VARCHAR"}

PROVENANCE = """# Provenance

- Source: {name}, {git} at commit `{commit}`, directory `postgres/test-data`
  (`static/`, `dynamic/` and `substitution_parameters/`).
- Licence: Apache License 2.0, copyright Linked Data Benchmark Council. This
  directory is a converted copy: the changes are listed below.
- What it is: LDBC's own small test data set, output of the official SNB
  Interactive v1 datagen (250 persons and 1 year asked for, CsvMergeForeign
  serializer). **It is synthetic.** The people, their names, e-mail addresses,
  IP addresses, friendships and messages were made up by the generator. Tag
  names and snippets of message text come from DBpedia (articles on public
  figures, places and works), as LDBC ships them.
- Built by `prep.py --size sample`: the whole data set, nothing sampled out.
  - Left out: the `url` columns, `forum_hasTag_tag` (no query here reads it),
    the update streams, the IP address and browser of messages.
  - Posts and comments are one table, `message`; likes of posts and comments
    are one table, and so are their tags. Post and comment ids do not overlap.
  - `knows` has each friendship twice, once each way.
- `params.parquet` is one row, a value for every query parameter. The `ic*`
  values are the first line of LDBC's parameter files, except IC3's and IC14's,
  which, with the `bi*` values, come from the rule in `prep_params.sql`.
  `bi17_tag` was picked by hand so that BI17 has rows.

| Table | Rows |
|---|---:|
"""


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def ursa(binary: str, sql: str) -> list[list[str]]:
    p = subprocess.run(
        [binary, "--no-init", "--format", "csv"], input=sql, capture_output=True, text=True
    )
    if p.returncode != 0:
        sys.exit(f"prep.py: ursa failed:\n{p.stderr.strip()}")
    return list(csv.reader(io.StringIO(p.stdout)))


def find_layout(src: Path) -> tuple[str, Path, str]:
    """(layout, the directory that holds static/ and dynamic/, file extension)."""
    roots = [src, *sorted(p.parent for p in src.rglob("dynamic") if p.is_dir())]
    for root in roots:
        if list(root.glob("dynamic/person_[0-9]*.csv")):
            return "v1", root, ".csv"
        for ext in (".csv", ".csv.gz"):
            if list(root.glob(f"dynamic/Person/part-*{ext}")):
                return "spark", root, ext
    sys.exit(
        f"prep.py: no datagen output under {src}: expected dynamic/person_0_0.csv (v1, "
        "csv_merge_foreign) or dynamic/Person/part-*.csv (Spark, composite-merged-fk)"
    )


def check_v1(root: Path) -> None:
    """Refuse the v1 serializers that are not CsvMergeForeign with text dates."""
    with open(next(root.glob("dynamic/person_[0-9]*.csv")), encoding="utf-8") as f:
        header, first = f.readline().rstrip("\n").split("|"), f.readline().split("|")
    if header[-1] != "place":
        sys.exit(f"prep.py: {root} is not the csv_merge_foreign layout (person header: {header})")
    if first[5].isdigit():
        sys.exit(f"prep.py: {root} has integer dates; use the set without -longdateformatter")


def official_params(params: Path, skip: tuple[int, ...] = ()) -> dict[str, str]:
    """LDBC's first parameters for each Interactive query, as SQL by our column name."""

    def ts(ms: str, days: int = 0) -> str:
        t = datetime.fromtimestamp(int(ms) / 1000, UTC) + timedelta(days=days)
        return f"CAST('{t:%Y-%m-%d %H:%M:%S}' AS TIMESTAMP)"

    def text(s: str) -> str:
        return "'" + s.replace("'", "''") + "'"

    out: dict[str, str] = {}
    for n in range(1, 15):
        f = params / f"interactive_{n}_param.txt"
        if n in skip or not f.exists():
            continue
        with open(f, encoding="utf-8", newline="") as fh:
            row = next(csv.DictReader(fh, delimiter="|", quoting=csv.QUOTE_NONE))
        q = f"ic{n}_"
        for key, value in row.items():
            if key in ("personId", "person1Id", "person2Id"):
                name = {"personId": "person", "person1Id": "person1", "person2Id": "person2"}[key]
                out[q + name] = f"CAST({int(value)} AS BIGINT)"
            elif key == "startDate":
                out[q + "start"] = ts(value)
                out[q + "end"] = ts(value, int(row["durationDays"]))
            elif key in ("maxDate", "minDate"):
                out[q + ("max_date" if key == "maxDate" else "min_date")] = ts(value)
            elif key == "month":
                out[q + "month"] = f"CAST({int(value)} AS INT)"
            elif key == "workFromYear":
                out[q + "before_year"] = f"CAST({int(value)} AS INT)"
            elif key in ("firstName", "tagName", "tagClassName", "countryName"):
                name = {"firstName": "first_name", "tagName": "tag", "tagClassName": "tag_class"}
                out[q + name.get(key, "country")] = text(value)
    return out


def official_bi_params(params: Path, line: int = 1) -> dict[str, str]:
    """A line of LDBC's parameters for each BI query, as SQL by our column name."""
    out: dict[str, str] = {}
    for query, names in BI_PARAMS.items():
        with open(params / f"{query}.csv", encoding="utf-8", newline="") as f:
            rows = list(csv.reader(f, delimiter="|", quoting=csv.QUOTE_NONE))
        first = BI_FIRST_LINE.get(query, 1)
        header, values = rows[0], rows[(first + line - 2) % (len(rows) - 1) + 1]
        for column, value in zip(header, values, strict=True):
            name, _, kind = column.partition(":")
            if name in names:
                quoted = value.replace("'", "''")
                out[names[name]] = f"CAST('{quoted}' AS {BI_TYPES[kind]})"
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", choices=("sample", "mid", "interactive"), default="sample")
    ap.add_argument("--sf", choices=("1", "10"), default="10", help="mid: the scale factor")
    ap.add_argument(
        "--bi-params-line",
        type=int,
        default=1,
        metavar="N",
        help="mid: which line of LDBC's BI parameter files to use (default 1)",
    )
    ap.add_argument("--src", type=Path, help="datagen output to read instead of fetch.py's")
    ap.add_argument("--out", type=Path, help="where to write the tables")
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "ldbc-snb",
        help="default ~/.cache/ursa-usecases/ldbc-snb",
    )
    ap.add_argument("--ursa", default=default_ursa())
    a = ap.parse_args()
    sample = a.size == "sample" and not a.src
    raw = a.cache / "raw"
    if a.src:
        src = a.src
        if not a.out:
            ap.error("--src needs --out")
    elif sample:
        src = raw / "ldbc_snb_interactive_v1_impls" / "postgres" / "test-data"
    else:
        src = raw / ("interactive-sf1" if a.size == "interactive" else f"bi-sf{a.sf}")
    if not src.is_dir():
        sys.exit(f"prep.py: no data at {src}; run fetch.py first")
    out = a.out or (
        HERE / "sample"
        if sample
        else a.cache / "interactive-sf1"
        if a.size == "interactive"
        else a.cache / ("mid" if a.sf == "10" else f"sf{a.sf}")
    )
    out = out.resolve()
    out.mkdir(parents=True, exist_ok=True)

    layout, root, ext = find_layout(src.resolve())
    if layout == "v1":
        check_v1(root)
    print(f"reading {root} ({layout} layout)", flush=True)
    views = (HERE / f"prep_{layout}.sql").read_text()
    views = views.replace("{src}", root.as_posix()).replace("{ext}", ext).replace("{q}", NO_QUOTE)
    ursa(a.ursa, views + (HERE / "prep.sql").read_text().replace("{out}", out.as_posix()))

    found = [p for p in (root, root.parent) if (p / "substitution_parameters").is_dir()]
    if a.size == "interactive" and not a.src:
        params = sorted((raw / "interactive-sf1-parameters").glob("substitution_parameters*"))
        fixed = official_params(params[0]) if params else {}
    else:
        fixed = official_params(found[0] / "substitution_parameters", RULE_ONLY) if found else {}
    bi_params = sorted((raw / "bi-parameters").rglob(f"parameters-sf{a.sf}"))
    if a.size == "mid" and not a.src:
        if not bi_params:
            sys.exit("prep.py: LDBC's BI parameters are missing; run fetch.py first")
        fixed |= official_bi_params(bi_params[0], a.bi_params_line)
    if sample:
        fixed["bi17_tag"] = f"'{SAMPLE_BI17_TAG}'"
    replace = ", ".join(f"{sql} AS {name}" for name, sql in fixed.items())
    pick = f"* REPLACE ({replace})" if fixed else "*"
    rows = ursa(
        a.ursa,
        (HERE / "prep_params.sql").read_text().replace("{out}", out.as_posix())
        + f"COPY (SELECT {pick} FROM rule) TO '{out.as_posix()}/params.parquet';\n",
    )
    if rows[-1] != ["1"]:
        sys.exit(f"prep.py: the parameter rule gave {rows[-1][0]} rows, expected 1")

    counts = " UNION ALL ".join(
        f"SELECT {i} AS n, '{t}' AS t, count(*) AS c FROM '{out.as_posix()}/{t}.parquet'"
        for i, t in enumerate(TABLES)
    )
    table = [(t, int(c)) for _, t, c in ursa(a.ursa, f"SELECT * FROM ({counts}) ORDER BY n")[1:]]
    for t, c in table:
        print(f"{t:14} {c:>12,}")
    if sample:
        with open(HERE / "usecase.toml", "rb") as f:
            source = tomllib.load(f)["sources"][0]
        text = PROVENANCE.format(**{k: source[k] for k in ("name", "git", "commit")})
        text += "".join(f"| `{t}` | {c:,} |\n" for t, c in table)
        (out / "PROVENANCE.md").write_text(text)
    print(f"wrote {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
