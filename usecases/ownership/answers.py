"""The planted answers, worked out by hand from ``make_fixture.py``, checked
against ``expected/``.

``run.py`` checks that Ursa still gives the answers in ``expected/``. This
checks that those answers are the right ones. It covers the invented sample only:
``compare/compare.py`` checks the real cut. Nothing below is computed from
the data: it is what the fixture was built to contain. Usage::

    python3 usecases/ownership/answers.py

Standard library only.
"""

from __future__ import annotations

import csv
import hashlib
import hmac
import sys
from pathlib import Path

from make_fixture import lei

HERE = Path(__file__).resolve().parent
UK20 = "gb:ZZ000020"  # the UK company with no LEI
# the sanctioned person
P9 = "person:" + hmac.new(b"fixture", b"os|NK-FIXTURE-P9", hashlib.sha256).hexdigest()[:16]
P1 = "person:" + hmac.new(b"fixture", b"PSC-PERSON-0001|1900|1", hashlib.sha256).hexdigest()[:16]


def k(code: str) -> str:
    return f"lei:{lei(code)}"


def n(code: str) -> str:
    return f"Fixture Company {code} (fictional)"


def table(name: str) -> list[tuple[str, ...]]:
    with open(HERE / "expected" / f"{name}.csv", newline="") as f:
        return [tuple(r) for r in list(csv.reader(f))[1:]]


def number(x: str) -> str:
    return x.removesuffix(".0")


PART_WAY = "1 the record names a company part-way up the walk"

PLANTED = {
    # Direct: A 7, B 3, C 1, D 4, F 4, H 1, J 1, K 2, L 1. The ended one (E1)
    # and the one to an LEI not in Level 1 (A7 to X9) are left out.
    "01-shape": {
        ("gleif", "direct", "24", "24", "19", "0"),
        ("gleif", "fund", "1", "1", "1", "0"),
        ("gleif", "ultimate", "22", "22", "10", "0"),
        ("opensanctions", "owner", "3", "3", "3", "3"),
        ("psc", "psc", "6", "6", "4", "6"),
    },
    "03-check-against-gleif": {
        ("1 same ultimate parent", "18", "1"),
        ("2 different ultimate parent", "1", "1"),
        ("3 walk finds one, GLEIF records none", "1", "0"),
        ("4 walk never ends (a cycle)", "4", "0"),
        ("5 GLEIF records one, but no direct parent", "1", "0"),
    },
    # B2's record names B1, which the walk passes on its way to B0. B2's LEI has
    # lapsed, and B0 gives the reason NON_CONSOLIDATING for having no parent.
    "04-disagreements": {(PART_WAY, "1", "1", "1", "0", "0", "1")},
    # Every group but the cycle, which has no top.
    "05-group-size": {
        (k("A0"), n("A0"), "7", "5", "1"),
        (k("F0"), n("F0"), "4", "4", "2"),
        (k("B0"), n("B0"), "3", "2", "1"),
        (k("K0"), n("K0"), "2", "1", "2"),
        (k("C0"), n("C0"), "1", "1", "1"),
        (k("H1"), n("H1"), "1", "1", "1"),
        (k("J0"), n("J0"), "1", "1", "1"),
        (k("L0"), n("L0"), "1", "1", "1"),
    },
    "07-exposure": {
        ("held by a sanctioned party", "1", "3"),
        ("held by a sanctioned party", "2", "3"),
        ("held by a sanctioned party", "3", "1"),
        ("holds a sanctioned party", "1", "1"),
    },
    "08-exposed-entities": {
        (k("F1"), k("F0"), "1"),
        (UK20, k("F0"), "1"),
        (k("H1"), P9, "1"),
        (k("F2"), k("F0"), "2"),
        (k("F3"), k("F0"), "2"),
        (k("H2"), P9, "2"),
        (k("F4"), k("F0"), "3"),
    },
    # F4 is held through F3, which has two ways up to F0.
    "09-exposure-paths": {
        ("0", "0", k("F4"), k("F3"), "gleif", "", ""),
        ("0", "1", k("F3"), UK20, "psc", "25", "50"),
        ("0", "2", UK20, k("F0"), "opensanctions", "80", "80"),
        ("1", "0", k("F4"), k("F3"), "gleif", "", ""),
        ("1", "1", k("F3"), k("F2"), "gleif", "", ""),
        ("1", "2", k("F2"), k("F1"), "gleif", "", ""),
        ("1", "3", k("F1"), k("F0"), "gleif", "", ""),
    },
    "10-chokepoints": {(k("F3"),)},
    "11-hidden-groups": {(k("J0"), "3", "5")},
    "12-who-joins-them": {(P1, "person", "3", "50")},
    "13-disagreeing-tops": {(k("B0"), n("B0"), k("B1"), n("B1"), PART_WAY, "1")},
    # Level 1: A1 A6 B1 C1 F1 H2 J1 K1 K2 L1. Level 2: A2 A7 B2 B3 F2. Level 3:
    # A3 F3. Level 4: A4 F4. Level 5: A5.
    "14-levels": {
        ("1", "10", "8"),
        ("2", "5", "3"),
        ("3", "2", "2"),
        ("4", "2", "2"),
        ("5", "1", "1"),
    },
    # Of the 38 LEI entities, 24 have a direct parent (21 of them an ultimate one
    # too: not C1, D3 or D4) and three give a reason for having none.
    "15-why-no-parent": {
        ("gives a direct parent", "24", "21"),
        ("NATURAL_PERSONS", "1", "0"),
        ("NON_CONSOLIDATING", "1", "0"),
        ("NO_LEI", "1", "1"),
        ("no parent and no reason", "11", "0"),
    },
}


def main() -> int:
    bad = []
    for name, want in PLANTED.items():
        got = {tuple(number(x) for x in row) for row in table(name)}
        print(f"{name:26} {'ok' if got == want else 'WRONG'}")
        if got != want:
            bad.append(name)
            print(f"  missing {sorted(want - got)}\n  extra {sorted(got - want)}")
    # The deepest chain: A5 is five levels under A0.
    ok = table("02-ultimate-parent")[0] == (k("A5"), k("A0"), n("A0"), "5")
    # The cycle: three entities, each three steps from itself.
    loop = {(r[0], r[1]) for r in table("06-cycles")}
    ok_loop = loop == {(k(c), "3") for c in ("D1", "D2", "D3")}
    for name, good in (("02-ultimate-parent", ok), ("06-cycles", ok_loop)):
        print(f"{name:26} {'ok' if good else 'WRONG'}")
        bad += [] if good else [name]
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
