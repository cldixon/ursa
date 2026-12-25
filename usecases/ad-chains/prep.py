"""Turn plane-text's two tables into the graph's tables, for one size.

``--size sample`` reads ``sample/raw/`` (the made-up input ``fixture.py``
writes) and writes ``sample/``. ``--size mid`` reads ``<cache>/raw/``, where
``fetch.py`` put the real files, and writes ``<cache>/mid/``. The code is the
same for both; only the input differs.

What it does, with ``normalize.py``:

- AD numbers to one spelling, one row per AD (the last row wins, so a
  correction replaces what it corrects), and a stub row (``in_data`` false) for
  an AD that is only mentioned by others.
- One ``supersedes`` edge per pair, from the newer AD to the older, from
  either column: ``supersedes`` on the newer or ``superseded_by`` on the older.
  A link to itself or to a later-numbered AD is left out and listed in
  ``rejects.parquet``, so the graph can't have a cycle.
- Makes and models to one spelling, and an ``applies_to`` edge per AD and
  model. Every piece of text and what became of it is in ``model_map.parquet``.
- Operators: registered owners that are organizations. An owner that is a
  person is never written, whatever the input holds.

Usage::

    python3 usecases/ad-chains/prep.py --size sample|mid [--cache DIR] [--ursa PATH]

Standard library only, plus the ``ursa`` binary, which reads and writes the
Parquet files.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict
from pathlib import Path

import tomllib
from normalize import (
    ad_key,
    ad_numbers,
    company,
    in_family,
    make_of,
    model_of,
    model_terms,
    squash,
)

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent

# The columns of each table written: name, SQL type.
TABLES = {
    "ads": [
        ("id", "VARCHAR"),
        ("effective_date", "DATE"),
        ("subject", "VARCHAR"),
        ("in_data", "BOOLEAN"),
    ],
    "models": [("id", "VARCHAR"), ("make", "VARCHAR"), ("model", "VARCHAR")],
    "aircraft": [("id", "VARCHAR"), ("year_built", "INTEGER")],
    "operators": [("id", "VARCHAR"), ("owner_type", "VARCHAR")],
    "supersedes": [("src", "VARCHAR"), ("dst", "VARCHAR"), ("stated_by", "VARCHAR")],
    "applies_to": [("src", "VARCHAR"), ("dst", "VARCHAR"), ("rule", "VARCHAR")],
    "registered_as": [("src", "VARCHAR"), ("dst", "VARCHAR")],
    "operated_by": [("src", "VARCHAR"), ("dst", "VARCHAR")],
    "model_map": [
        ("source", "VARCHAR"),
        ("make_text", "VARCHAR"),
        ("model_text", "VARCHAR"),
        ("model", "VARCHAR"),
        ("rule", "VARCHAR"),
        ("n", "BIGINT"),
    ],
    "rejects": [
        ("ad", "VARCHAR"),
        ("column_name", "VARCHAR"),
        ("text", "VARCHAR"),
        ("reason", "VARCHAR"),
    ],
}


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def sql_path(path: Path) -> str:
    return path.resolve().as_posix().replace("'", "''")


def ursa(binary: str, sql: str) -> str:
    p = subprocess.run(
        [binary, "--no-init", "--format", "csv", f"--command={sql}"], capture_output=True, text=True
    )
    if p.returncode != 0:
        sys.exit(f"ursa failed:\n{p.stderr.strip()}")
    return p.stdout


def read_table(binary: str, path: Path, columns: dict[str, str], work: Path) -> list[dict]:
    """The rows of a Parquet file, with this use case's names for the columns
    (``[columns.*]`` in usecase.toml maps them to the file's)."""
    if not path.exists():
        sys.exit(f"prep.py: {path} is missing; run fetch.py first")
    src = sql_path(path)
    have = ursa(binary, f"DESCRIBE SELECT * FROM '{src}'").splitlines()[1:]
    have = {line.split(",")[0] for line in have}
    missing = {ours: theirs for ours, theirs in columns.items() if theirs and theirs not in have}
    if missing:
        sys.exit(
            f"prep.py: {path} has no column {', '.join(missing.values())}. It has:"
            f" {', '.join(sorted(have))}. Correct [columns] in usecase.toml"
            ' ("" for a column the file does not have).'
        )
    pick = ", ".join(
        f'"{theirs}" AS {ours}' if theirs else f"NULL AS {ours}" for ours, theirs in columns.items()
    )
    out = work / f"{path.stem}.ndjson"
    ursa(binary, f"COPY (SELECT {pick} FROM '{src}') TO '{sql_path(out)}'")
    # COPY leaves a NULL out of a JSON line; put the column back.
    empty = dict.fromkeys(columns)
    with open(out) as f:
        return [{**empty, **json.loads(line)} for line in f]


def text_of(value: object) -> str:
    """A cell as text; a list of strings joined with semicolons."""
    if isinstance(value, list):
        return "; ".join(str(v) for v in value if v is not None)
    return "" if value is None else str(value)


def chains(rows: list[dict], out: dict[str, list]) -> dict[str, dict]:
    """The ADs, one row each, and the supersedes edges among them."""
    ads: dict[str, dict] = {}
    for r in rows:
        number = ad_numbers(text_of(r["ad_number"]))
        if len(number) != 1:
            out["rejects"].append((None, "ad_number", text_of(r["ad_number"]), "no AD number"))
            continue
        # Of two rows for one AD, the later in effect; then the later in the file.
        old = ads.get(number[0])
        if old is None or text_of(r["effective_date"]) >= text_of(old["effective_date"]):
            ads[number[0]] = r
    stated: dict[tuple[str, str], set[str]] = defaultdict(set)
    for ad, r in ads.items():
        for column in ("supersedes", "superseded_by"):
            text = text_of(r[column])
            found = ad_numbers(text)
            if text.strip() and not found:
                out["rejects"].append((ad, column, text, "no AD number"))
            for other in found:
                new, old = (ad, other) if column == "supersedes" else (other, ad)
                if new == old:
                    out["rejects"].append((ad, column, text, "the AD itself"))
                elif ad_key(new) < ad_key(old):
                    out["rejects"].append((ad, column, text, "supersedes a later AD"))
                else:
                    stated[(new, old)].add(column)
    mentioned = {n for edge in stated for n in edge}
    for ad in sorted(ads.keys() | mentioned, key=ad_key):
        r = ads.get(ad)
        date, subject = (r["effective_date"], r["subject"]) if r else (None, None)
        out["ads"].append((ad, date, subject, r is not None))
    for (new, old), columns in sorted(stated.items()):
        by = "both" if len(columns) == 2 else next(iter(columns))
        out["supersedes"].append((new, old, by))
    return ads


def split_makes(value: object) -> list[str]:
    """An AD's makes: a list, or text with semicolons between makes (but not
    those inside "previously held by A; B")."""
    if isinstance(value, list):
        return [make for v in value if v for make in split_makes(str(v))]
    text = text_of(value)
    if "(" in text:
        return [text]
    return [t.strip() for t in text.split(";") if t.strip()]


def fleet(ads: dict[str, dict], rows: list[dict], owner_types: set[str], out: dict[str, list]):
    """Models, and the edges from ADs and aircraft to them."""
    ad_makes = {
        ad: [(m, make_of(m, text_of(r["model"]))) for m in split_makes(r["make"])]
        for ad, r in ads.items()
    }
    named = {make for makes in ad_makes.values() for _, make in makes}

    # Aircraft first: the registry's models are the vocabulary.
    spelled: dict[tuple[str, str], Counter] = defaultdict(Counter)
    parsed = {}
    seen_map: Counter = Counter()
    for r in rows:
        n = text_of(r["n_number"]).strip().upper()
        n = n if n.startswith("N") else f"N{n}"
        make_text, model_text = text_of(r["make"]).strip(), text_of(r["model"]).strip()
        make = make_of(make_text, model_text)
        model = model_of(make, model_text)
        # The make of a home-built aircraft is often its builder's name, so a
        # make that no AD names is counted and not written down.
        known = make in named and bool(model)
        parsed[n] = (r, (make, squash(model)) if known else None, make_text, model_text)
        if known:
            spelled[(make, squash(model))][model] += 1
    # Of several spellings of one model, the commonest, then the first.
    display = {k: min(c, key=lambda m: (-c[m], m)) for k, c in spelled.items()}
    models: dict[str, tuple[str, str]] = {f"{k[0]} {m}": (k[0], m) for k, m in display.items()}
    of_make = defaultdict(list)
    for (make, _), model in sorted(display.items()):
        of_make[make].append(model)
    operators: dict[str, Counter] = defaultdict(Counter)
    for n, (r, key, make_text, model_text) in sorted(parsed.items()):
        year = str(r["year"] or "").strip()
        out["aircraft"].append((n, int(year) if year.isdigit() and int(year) else None))
        if key:
            out["registered_as"].append((n, f"{key[0]} {display[key]}"))
            model = f"{key[0]} {display[key]}"
            seen_map[("aircraft", make_text, model_text, model, "registry")] += 1
        else:
            seen_map[("aircraft", None, None, None, "make in no AD")] += 1
        kind = text_of(r["owner_type"]).strip()
        name = company(text_of(r["owner_name"]))
        if name and kind.upper() in owner_types:
            operators[name][kind] += 1
            out["operated_by"].append((n, name))
    out["operators"] = [(o, min(c, key=lambda k: (-c[k], k))) for o, c in sorted(operators.items())]

    applies: dict[tuple[str, str], str] = {}
    for ad, r in sorted(ads.items()):
        model_text = text_of(r["model"])
        found = []  # (make text, make, term, the registry models it covers)
        for make_text, make in ad_makes[ad] or [("", "")]:
            terms = model_terms(make, model_text) if make else None
            if terms is None:
                seen_map[("ad", make_text, model_text, None, "unmatched")] += 1
                continue
            for term, series in terms:
                found.append(
                    (make_text, make, term, match(make, term, series, display, of_make[make]))
                )
        # An AD that names several makes is tried with each of them: a model
        # that is one make's is not also missing from the others.
        placed = {squash(term) for _, _, term, hits in found if hits}
        for make_text, make, term, hits in found:
            if not hits and term == "*":
                seen_map[("ad", make_text, model_text, None, "unmatched")] += 1
            elif not hits and squash(term) not in placed:
                # A model no aircraft is registered as: a node with no fleet.
                models.setdefault(f"{make} {term}", (make, term))
                hits = [(term, "no aircraft")]
            for model, rule in hits:
                applies.setdefault((ad, f"{make} {model}"), rule)
                seen_map[("ad", make_text, model_text, f"{make} {model}", rule)] += 1
    out["applies_to"] = [(a, m, rule) for (a, m), rule in sorted(applies.items())]
    out["models"] = [(i, *mm) for i, mm in sorted(models.items())]
    out["model_map"] = [
        (*k, n) for k, n in sorted(seen_map.items(), key=lambda kv: tuple(str(x) for x in kv[0]))
    ]


def match(make: str, term: str, series: bool, display: dict, models: list[str]):
    """The registry models an AD's term covers, and by which rule."""
    if term == "*":
        return [(m, "all models") for m in models]
    exact = display.get((make, squash(term)))
    if exact and not series:
        return [(exact, "exact")]
    family = [m for m in models if in_family(m, term)]
    if exact and exact not in family:
        family.append(exact)
    # Without the word "series", a name that is no model by itself but starts
    # others (Q300) is read as a family too, and marked as a guess.
    return [
        (m, "exact" if m == exact else "series" if series else "family, a guess") for m in family
    ]


def write_tables(binary: str, out: dict[str, list], target: Path, work: Path) -> None:
    target.mkdir(parents=True, exist_ok=True)
    sql = []
    for name, columns in TABLES.items():
        # The first line is a row of every column that is then left out, so an
        # all-NULL or empty table keeps its columns.
        path = work / f"{name}.ndjson"
        with open(path, "w") as f:
            f.write(json.dumps({"n_": 0, **{c: PLACEHOLDER[t] for c, t in columns}}) + "\n")
            for i, row in enumerate(out[name], 1):
                record = dict(zip((c for c, _ in columns), row, strict=True))
                f.write(json.dumps({"n_": i, **record}) + "\n")
        casts = ", ".join(f"CAST({c} AS {t}) AS {c}" for c, t in columns)
        sql.append(
            f"COPY (SELECT {casts} FROM"
            f" (SELECT * FROM '{sql_path(path)}' WHERE n_ > 0 ORDER BY n_))"
            f" TO '{sql_path(target)}/{name}.parquet'"
        )
    ursa(binary, ";\n".join(sql))


PLACEHOLDER = {"VARCHAR": "", "DATE": "2000-01-01", "BOOLEAN": False, "INTEGER": 0, "BIGINT": 0}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", choices=["sample", "mid"], required=True)
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "ad-chains",
    )
    ap.add_argument("--ursa", default=default_ursa())
    a = ap.parse_args()
    with open(HERE / "usecase.toml", "rb") as f:
        spec = tomllib.load(f)
    sample = a.size == "sample"
    raw = HERE / "sample" / "raw" if sample else a.cache / "raw"
    target = HERE / "sample" if sample else a.cache / a.size
    ads_file, aircraft_file = (s["file"] for s in spec["sources"])
    out: dict[str, list] = {name: [] for name in TABLES}
    with tempfile.TemporaryDirectory(prefix="ad-chains-") as tmp:
        work = Path(tmp)
        ad_rows = read_table(a.ursa, raw / ads_file, spec["columns"]["ads"], work)
        craft = read_table(a.ursa, raw / aircraft_file, spec["columns"]["aircraft"], work)
        ads = chains(ad_rows, out)
        kinds = {k.upper() for k in spec["columns"]["organization_owner_types"]}
        fleet(ads, craft, kinds, out)
        write_tables(a.ursa, out, target, work)
    counts = ", ".join(f"{len(rows):,} {name}" for name, rows in out.items())
    print(f"read {len(ad_rows):,} AD rows and {len(craft):,} aircraft; wrote {target}: {counts}")
    if craft and not out["operators"]:
        kinds_seen = sorted({text_of(r["owner_type"]) for r in craft})
        print(f"prep.py: no operators; owner types in the file: {kinds_seen[:20]}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
