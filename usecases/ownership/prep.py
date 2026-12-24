"""Build ``nodes.parquet`` and ``edges.parquet`` from the three sources.

``--size sample`` reads the invented files in ``fixture/`` and writes the
committed ``sample/``. ``--size mid`` reads what ``fetch.py`` put in
``<cache>/raw/`` and writes ``<cache>/mid/``. Both use the same code and give
the same columns (README.md lists them).

What it does:

1. GLEIF Level 1: one node per LEI. Names of sole proprietors are left out,
   as they are people's names.
2. GLEIF Level 2: active relationships, one edge each, child to parent.
3. OpenSanctions: ``Ownership`` records, and a ``sanctioned`` flag on every
   entity whose topics include ``sanction``. Entities are matched by LEI, or by
   UK company number. Never by name.
4. Companies House PSC: current holdings only, one edge from the company to each
   holder. The register has millions of companies with no LEI, so it is read
   upwards from the companies already in the graph: once for their holders,
   then again for the holders of any UK company that turned up, until none does.

A person's name is never written. The register gives the same person a
different id at each company, so to see one person behind two companies the
name and the month and year of birth are combined into a keyed hash (HMAC) and
only the hash is kept. On ``mid`` the key is random and stays in the cache.

Usage::

    python3 usecases/ownership/prep.py --size sample|mid [--cache DIR] [--ursa PATH]

Standard library only, plus the ``ursa`` binary to write Parquet.
"""

from __future__ import annotations

import argparse
import contextlib
import csv
import hashlib
import hmac
import io
import json
import os
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
import zipfile
from collections import Counter
from collections.abc import Iterator
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent

# Companies House in GLEIF's list of registration authorities: England and
# Wales, Northern Ireland, Scotland.
UK_REGISTERS = {"RA000585", "RA000586", "RA000587"}
UK_COUNTRY = re.compile(
    r"\b(uk|united kingdom|great britain|england|wales|scotland|northern ireland)\b", re.I
)
RELATIONS = {
    "IS_DIRECTLY_CONSOLIDATED_BY": "direct",
    "IS_ULTIMATELY_CONSOLIDATED_BY": "ultimate",
    "IS_INTERNATIONAL_BRANCH_OF": "branch",
    "IS_FUND-MANAGED_BY": "fund",
    "IS_SUBFUND_OF": "fund",
    "IS_FEEDER_TO": "fund",
}
SHARES = re.compile(r"^ownership-of-shares-(\d+)-to-(\d+)-percent")
LEI_COLUMNS = {
    "lei": "LEI",
    "name": "Entity.LegalName",
    "country": "Entity.LegalAddress.Country",
    "register": "Entity.RegistrationAuthority.RegistrationAuthorityID",
    "number": "Entity.RegistrationAuthority.RegistrationAuthorityEntityID",
    "category": "Entity.EntityCategory",
    "status": "Entity.EntityStatus",
}
RR_COLUMNS = {
    "child": "Relationship.StartNode.NodeID",
    "parent": "Relationship.EndNode.NodeID",
    "type": "Relationship.RelationshipType",
    "status": "Relationship.RelationshipStatus",
}


@contextlib.contextmanager
def open_text(path: Path) -> Iterator[io.TextIOBase]:
    """A text stream over a plain file, or over the one file in a zip."""
    if path.suffix != ".zip":
        with open(path, encoding="utf-8-sig", newline="") as f:
            yield f
        return
    with zipfile.ZipFile(path) as z:
        names = [n for n in z.namelist() if not n.endswith("/")]
        if len(names) != 1:
            sys.exit(f"prep.py: expected one file in {path}, found {names}")
        with z.open(names[0]) as raw:
            yield io.TextIOWrapper(raw, encoding="utf-8-sig", newline="")


def read_columns(path: Path, columns: dict[str, str]) -> Iterator[dict[str, str]]:
    """The named CSV columns of each row; stops if the file lacks one."""
    with open_text(path) as f:
        rows = csv.reader(f)
        header = next(rows)
        missing = [c for c in columns.values() if c not in header]
        if missing:
            sys.exit(f"prep.py: {path} has no column {missing}; its header is {header[:40]}")
        at = {k: header.index(c) for k, c in columns.items()}
        for r in rows:
            yield {k: r[i].strip() for k, i in at.items()}


def uk_number(raw: str) -> str | None:
    """A Companies House number as the register writes it (eight characters)."""
    n = re.sub(r"\s+", "", raw or "").upper()
    if n.isdigit() and len(n) < 8:
        n = n.zfill(8)
    return n if re.fullmatch(r"[A-Z0-9]{2}\d{5}[A-Z0-9]", n) else None


class Graph:
    """Nodes by key, and one row per distinct edge."""

    def __init__(self) -> None:
        self.ids: dict[str, int] = {}
        self.nodes: list[list] = []  # key, kind, name, country, status, sanctioned
        self.edges: dict[tuple[int, int, str, str], tuple[str, str]] = {}
        self.uk: dict[str, str] = {}  # company number -> node key
        self.left_out: Counter[str] = Counter()

    def node(self, key: str, kind: str, name="", country="", status="") -> int:
        if key not in self.ids:
            self.ids[key] = len(self.nodes)
            self.nodes.append([key, kind, name, country, status, False])
        return self.ids[key]

    def uk_company(self, number: str) -> int:
        key = self.uk.setdefault(number, f"gb:{number}")
        return self.node(key, "company", country="GB")

    def edge(self, src: int, dst: int, relation: str, source: str, low="", high="") -> None:
        if src == dst:
            self.left_out["edges from an entity to itself"] += 1
            return
        self.edges.setdefault((src, dst, relation, source), (low, high))


def add_gleif(g: Graph, level1: Path, level2: Path) -> None:
    for r in read_columns(level1, LEI_COLUMNS):
        sole = r["category"] == "SOLE_PROPRIETOR"
        g.left_out["names of sole proprietors"] += sole
        key = f"lei:{r['lei']}"
        g.node(key, "company", "" if sole else r["name"], r["country"], r["status"])
        if r["register"] in UK_REGISTERS and (n := uk_number(r["number"])):
            g.uk.setdefault(n, key)
    for r in read_columns(level2, RR_COLUMNS):
        if r["status"] != "ACTIVE":
            g.left_out["GLEIF relationships that are not active"] += 1
            continue
        if r["type"] not in RELATIONS:
            g.left_out[f"GLEIF relationships of type {r['type']}"] += 1
            continue
        src, dst = g.ids.get(f"lei:{r['child']}"), g.ids.get(f"lei:{r['parent']}")
        if src is None or dst is None:
            g.left_out["GLEIF relationships with an LEI not in Level 1"] += 1
            continue
        g.edge(src, dst, RELATIONS[r["type"]], "gleif")


def add_sanctions(g: Graph, path: Path) -> None:
    """Ownership records and sanction flags. Names in the file are not read."""
    keys: dict[str, tuple[str, ...]] = {}  # entities matched to a company
    sanctioned: set[str] = set()
    people: set[str] = set()
    owns: list[tuple[str, str, str]] = []
    with open_text(path) as f:
        for line in f:
            e = json.loads(line)
            p = e["properties"]
            if e["schema"] == "Ownership":
                if p.get("endDate"):
                    g.left_out["OpenSanctions ownership that has ended"] += 1
                    continue
                share = next(iter(p.get("percentage", [])), "").strip(" %")
                share = share if re.fullmatch(r"\d+(\.\d+)?", share) else ""
                owns += [(a, o, share) for a in p.get("asset", []) for o in p.get("owner", [])]
                continue
            if "sanction" in p.get("topics", []):
                sanctioned.add(e["id"])
            if e["schema"] == "Person":
                people.add(e["id"])
                continue
            found = [f"lei:{x}" for x in p.get("leiCode", []) if f"lei:{x}" in g.ids]
            if not found and "gb" in p.get("jurisdiction", []) + p.get("country", []):
                numbers = {uk_number(x) for x in p.get("registrationNumber", [])} - {None}
                found = [g.uk.setdefault(n, f"gb:{n}") for n in sorted(numbers)]
            if found:
                keys[e["id"]] = tuple(found)

    def nodes(id: str) -> list[int]:
        kind = "person" if id in people else "company"
        out = [g.node(k, kind) for k in keys.get(id, (f"os:{id}",))]
        for i in out:
            g.nodes[i][5] = g.nodes[i][5] or id in sanctioned
        return out

    for asset, owner, share in owns:
        for s in nodes(asset):
            for d in nodes(owner):
                g.edge(s, d, "owner", "opensanctions", share, share)
    for id in sorted(sanctioned):
        if id in keys:
            nodes(id)
    g.left_out["sanctioned entities with no match and no ownership record"] = sum(
        id not in keys and f"os:{id}" not in g.ids for id in sanctioned
    )


def holder(g: Graph, data: dict, key: bytes) -> int | None:
    """The node for one PSC record's holder, or None if it names nobody."""
    kind = data.get("kind", "")
    if kind.startswith("individual"):
        born = data.get("date_of_birth") or {}
        name = " ".join((data.get("name") or "").upper().split())
        if not (name and born.get("year") and born.get("month")):
            g.left_out["PSC people without a name or birth date"] += 1
            return None
        text = f"{name}|{born['year']}|{born['month']}".encode()
        return g.node(f"person:{hmac.new(key, text, hashlib.sha256).hexdigest()[:16]}", "person")
    if kind.startswith(("corporate-entity", "legal-person")):
        ident = data.get("identification") or {}
        where = f"{ident.get('country_registered', '')} {ident.get('place_registered', '')}"
        number = uk_number(ident.get("registration_number", ""))
        if number and UK_COUNTRY.search(where):
            return g.uk_company(number)
        g.left_out["PSC corporate holders not matched to a UK number (own node each)"] += 1
        link = data["links"]["self"]
        return g.node(f"psc:{hashlib.sha256(link.encode()).hexdigest()[:16]}", "company")
    g.left_out["PSC statements and other records that name no holder"] += 1
    return None


def add_psc(g: Graph, paths: list[Path], key: bytes) -> None:
    done: set[str] = set()
    company = re.compile(r'"company_number"\s*:\s*"([^"]+)"')
    while todo := {n for n, k in g.uk.items() if k in g.ids} - done:
        print(f"reading the PSC register for {len(todo):,} companies", flush=True)
        for path in paths:
            with open_text(path) as f:
                for line in f:
                    m = company.search(line, 0, 200)
                    if not m or m.group(1) not in todo:
                        continue
                    data = json.loads(line)["data"]
                    if data.get("ceased_on") or data.get("ceased"):
                        g.left_out["PSC holdings that have ended"] += 1
                        continue
                    dst = holder(g, data, key)
                    if dst is None:
                        continue
                    bands = [
                        b for n in data.get("natures_of_control", []) if (b := SHARES.match(n))
                    ]
                    low, high = bands[0].groups() if bands else ("", "")
                    g.edge(g.uk_company(m.group(1)), dst, "psc", "psc", low, high)
        done |= todo


SQL = """
COPY (SELECT CAST(id AS BIGINT) AS id, key, kind, NULLIF(name, '') AS name,
             NULLIF(country, '') AS country, NULLIF(status, '') AS status,
             sanctioned = 'yes' AS sanctioned
      FROM read_json('{tmp}/nodes.ndjson') ORDER BY id) TO '{out}/nodes.parquet';
COPY (SELECT CAST(src AS BIGINT) AS src, CAST(dst AS BIGINT) AS dst, relation, source,
             CAST(NULLIF(share_min, '') AS DOUBLE) AS share_min,
             CAST(NULLIF(share_max, '') AS DOUBLE) AS share_max
      FROM read_json('{tmp}/edges.ndjson') ORDER BY src, dst, relation, source)
  TO '{out}/edges.parquet';
"""


def write(g: Graph, out: Path, ursa: str) -> None:
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        with open(Path(tmp) / "nodes.ndjson", "w") as f:
            for i, (key, kind, name, country, status, bad) in enumerate(g.nodes):
                row = {"id": i, "key": key, "kind": kind, "name": name, "country": country}
                row.update(status=status, sanctioned="yes" if bad else "no")
                f.write(json.dumps(row) + "\n")
        with open(Path(tmp) / "edges.ndjson", "w") as f:
            for (src, dst, relation, source), (low, high) in g.edges.items():
                row = {"src": src, "dst": dst, "relation": relation, "source": source}
                f.write(json.dumps({**row, "share_min": low, "share_max": high}) + "\n")
        sql = SQL.format(tmp=Path(tmp).as_posix(), out=out.resolve().as_posix())
        cmd = [ursa, "--no-init", "--format", "csv", f"--command={sql}"]
        p = subprocess.run(cmd, capture_output=True, text=True)
        if p.returncode != 0:
            sys.exit(f"prep.py: ursa failed:\n{p.stderr.strip()}")


def provenance(g: Graph, size: str, sources: str) -> str:
    kinds = Counter(n[1] for n in g.nodes)
    relations = Counter((source, relation) for _, _, relation, source in g.edges)
    lines = ["# Provenance", "", sources, ""]
    lines += [f"- Built by `prep.py --size {size}`."]
    lines += [
        f"- {len(g.nodes):,} nodes: {kinds['company']:,} companies, {kinds['person']:,} people"
    ]
    lines[-1] += f"; {sum(n[5] for n in g.nodes):,} flagged as sanctioned."
    lines += [f"- {len(g.edges):,} edges:"]
    lines += [f"  - {s} `{r}`: {n:,}" for (s, r), n in sorted(relations.items())]
    lines += ["- Left out, or worth knowing:"]
    lines += [f"  - {what}: {n:,}" for what, n in sorted(g.left_out.items()) if n]
    return "\n".join(lines) + "\n"


FIXTURE = """**Everything here is invented.** The sample is built from `fixture/`, which
`make_fixture.py` writes: hand-made files in the formats of the GLEIF golden
copy, the Companies House PSC snapshot and OpenSanctions. No row comes from
those sources, no company, person or sanction in it is real, and no number from
it says anything about the world. LEIs start `TEST00` and company numbers `ZZ`.
There are no personal names, not even invented ones.

Licence: as this repository (MIT or Apache-2.0)."""

REAL = """Built from the GLEIF golden copy, the Companies House PSC snapshot and
OpenSanctions; `raw/provenance.json` has each file's URL, date and SHA-256.
OpenSanctions is CC BY-NC 4.0: non-commercial use only. Do not commit or
publish these files."""


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", choices=("sample", "mid"), default="sample")
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "ownership",
        help="default ~/.cache/ursa-usecases/ownership",
    )
    ap.add_argument("--out", type=Path, help="default: sample/ or <cache>/mid")
    ap.add_argument("--ursa", default=default_ursa())
    a = ap.parse_args()
    if a.size == "sample":
        raw, out, key = HERE / "fixture", a.out or HERE / "sample", b"fixture"
        level1, level2, ftm = raw / "lei2.csv", raw / "rr.csv", raw / "entities.ftm.json"
        psc = [raw / "psc.jsonl"]
    else:
        raw, out = a.cache / "raw", a.out or a.cache / "mid"
        level1, level2, ftm = raw / "lei2.csv.zip", raw / "rr.csv.zip", raw / "entities.ftm.json"
        psc = sorted((raw / "psc").glob("*.zip"))
        key_file = a.cache / "person.key"
        if not key_file.exists():
            a.cache.mkdir(parents=True, exist_ok=True)
            key_file.touch(mode=0o600)
            key_file.write_bytes(secrets.token_bytes(32))
        key = key_file.read_bytes()
    missing = [str(p) for p in (level1, level2, ftm) if not p.exists()]
    if missing or not psc:
        sys.exit(f"prep.py: missing {missing or raw / 'psc'}; run fetch.py first")

    g = Graph()
    add_gleif(g, level1, level2)
    add_sanctions(g, ftm)
    add_psc(g, psc, key)
    write(g, out, a.ursa)
    text = provenance(g, a.size, FIXTURE if a.size == "sample" else REAL)
    (out / "PROVENANCE.md").write_text(text)
    print(f"wrote {out}: {len(g.nodes):,} nodes, {len(g.edges):,} edges")
    return 0


if __name__ == "__main__":
    sys.exit(main())
