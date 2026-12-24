"""Write ``fixture/``: small, invented files in the format of each real source.

Nothing here is real. Every company, person, identifier and sanction is made
up, to plant answers that can be worked out by hand (``answers.py`` holds
them). LEIs start ``TEST00`` and company numbers ``ZZ``, which no issuer
uses. Where the Companies House format has a person's name, the fixture
has an id such as ``PSC-PERSON-0001``: no names, not even invented ones.

``prep.py --size sample`` reads these files with the same code that reads the
real ones. Usage::

    python3 usecases/ownership/make_fixture.py

Standard library only.
"""

from __future__ import annotations

import csv
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "fixture"

# Codes for LEI entities. The first letter is the planted group (README.md).
CODES = (
    "A0 A1 A2 A3 A4 A5 A6 A7 B0 B1 B2 B3 C0 C1 C2 D1 D2 D3 D4 E0 E1 "
    "F0 F1 F2 F3 F4 H1 H2 J0 J1 K0 K1 K2 L0 L1 M0 N0 N1"
)

# child -> parent, IS_DIRECTLY_CONSOLIDATED_BY, active
DIRECT = (
    "A1>A0 A2>A1 A3>A2 A4>A3 A5>A4 A6>A0 A7>A1 "  # a chain five deep
    "B1>B0 B2>B1 B3>B1 "
    "C1>C0 "
    "D1>D2 D2>D3 D3>D1 D4>D1 "  # a cycle of three, and one entity under it
    "F1>F0 F2>F1 F3>F2 F4>F3 "  # F0 is sanctioned
    "H2>H1 J1>J0 K1>K0 K2>K0 L1>L0"
)

# child -> the ultimate parent GLEIF records, IS_ULTIMATELY_CONSOLIDATED_BY
ULTIMATE = (
    "A1>A0 A2>A0 A3>A0 A4>A0 A5>A0 A6>A0 A7>A0 "
    "B1>B0 B2>B1 B3>B0 "  # B2's record stops one level short of the walk
    "C2>C0 "  # C2 has an ultimate parent but no direct one; C1 the reverse
    "D1>D3 D2>D3 "  # a recorded top that is itself inside the cycle
    "F1>F0 F2>F0 F3>F0 F4>F0 H2>H1 J1>J0 K1>K0 K2>K0 L1>L0"
)

# Why an entity gives no parent. C2's direct parent has no LEI, so its ultimate
# parent is the only link it has.
EXCEPTIONS = {"A0": "NATURAL_PERSONS", "B0": "NON_CONSOLIDATING", "C2": "NO_LEI"}

COUNTRIES = {"A": "DE", "B": "FR", "C": "NL", "D": "LU", "F": "CY", "K": "IE"}
# LEI entities that also have a (made-up) Companies House number.
UK = {"F3": 3, "J0": 10, "L0": 11, "M0": 12, "N0": 13, "N1": 14, "K1": 15}


def lei(code: str) -> str:
    """``TEST00`` + the code, with ISO 17442 check digits."""
    body = f"TEST00FIXTURE000{code}"
    digits = "".join(str(int(c, 36)) for c in body + "00")
    return f"{body}{98 - int(digits) % 97:02d}"


def number(n: int) -> str:
    return f"ZZ{n:06d}"


def write_csv(name: str, header: list[str], rows: list[dict]) -> None:
    with open(OUT / name, "w", newline="") as f:
        w = csv.DictWriter(f, header, restval="", lineterminator="\n", quoting=csv.QUOTE_ALL)
        w.writeheader()
        w.writerows(rows)


def level1() -> None:
    rows = []
    for c in CODES.split():
        country = "GB" if c in UK else COUNTRIES.get(c[0], "SE")
        rows.append(
            {
                "LEI": lei(c),
                "Entity.LegalName": f"Fixture Company {c} (fictional)",
                "Entity.LegalAddress.Country": country,
                "Entity.RegistrationAuthority.RegistrationAuthorityID": "RA000585"
                if c in UK
                else "RA999999",
                "Entity.RegistrationAuthority.RegistrationAuthorityEntityID": number(UK[c])
                if c in UK
                else "",
                "Entity.LegalJurisdiction": country,
                "Entity.EntityCategory": "GENERAL",
                "Entity.LegalForm.EntityLegalFormCode": "",
                "Entity.LegalForm.OtherLegalForm": "",
                "Entity.EntityStatus": "ACTIVE",
                "Registration.RegistrationStatus": "LAPSED" if c in ("A3", "B2") else "ISSUED",
            }
        )
    write_csv("lei2.csv", list(rows[0]), rows)


def level2() -> None:
    rows = []

    def add(child: str, parent: str, kind: str, status: str = "ACTIVE") -> None:
        rows.append(
            {
                "Relationship.StartNode.NodeID": child,
                "Relationship.StartNode.NodeIDType": "LEI",
                "Relationship.EndNode.NodeID": parent,
                "Relationship.EndNode.NodeIDType": "LEI",
                "Relationship.RelationshipType": kind,
                "Relationship.RelationshipStatus": status,
                "Registration.RegistrationStatus": "PUBLISHED",
            }
        )

    for kind, pairs in (
        ("IS_DIRECTLY_CONSOLIDATED_BY", DIRECT),
        ("IS_ULTIMATELY_CONSOLIDATED_BY", ULTIMATE),
    ):
        for p in pairs.split():
            child, parent = p.split(">")
            add(lei(child), lei(parent), kind)
        add(lei("E1"), lei("E0"), kind, "INACTIVE")  # ended: must be ignored
    # A parent that is not in the Level 1 file: dropped and counted.
    add(lei("A7"), lei("X9"), "IS_DIRECTLY_CONSOLIDATED_BY")
    # Fund management is not ownership: kept as a row, in no graph.
    add(lei("M0"), lei("A0"), "IS_FUND-MANAGED_BY")
    write_csv("rr.csv", list(rows[0]), rows)


def exceptions() -> None:
    rows = [
        {
            "LEI": lei(c),
            "Exception.Category": f"{kind}_ACCOUNTING_CONSOLIDATION_PARENT",
            "Exception.Reason.1": reason,
        }
        for c, reason in EXCEPTIONS.items()
        for kind in ("DIRECT", "ULTIMATE")
        if (c, kind) != ("C2", "ULTIMATE")
    ]
    write_csv("repex.csv", list(rows[0]), rows)


def psc() -> None:
    lines = []

    def add(company: str, n: int, kind: str, **data) -> None:
        self_link = f"/company/{company}/persons-with-significant-control/{kind}/fixture{n:04d}"
        full = f"{kind}-person-with-significant-control"
        lines.append(
            {
                "company_number": company,
                "data": {"kind": full, "links": {"self": self_link}, **data},
            }
        )

    def person(company: str, n: int, who: int, year: int, share: str, **extra) -> None:
        add(
            company,
            n,
            "individual",
            name=f"PSC-PERSON-{who:04d}",
            date_of_birth={"month": 1, "year": year},
            natures_of_control=[f"ownership-of-shares-{share}-percent"],
            notified_on="2020-01-01",
            **extra,
        )

    def corporate(company: str, n: int, reg: str, share: str, country: str = "England") -> None:
        add(
            company,
            n,
            "corporate-entity",
            name="Fixture Holding (fictional)",
            identification={"country_registered": country, "registration_number": reg},
            natures_of_control=[f"ownership-of-shares-{share}-percent"],
            notified_on="2020-01-01",
        )

    # One person holds J0, L0 and M0: the hidden group.
    person(number(10), 1, 1, 1900, "75-to-100")
    person(number(11), 2, 1, 1900, "75-to-100")
    person(number(12), 3, 1, 1900, "50-to-75")
    # The same person's control of N0 has ended; N1's holder shares the
    # name field but not the birth year. Neither joins the group.
    person(number(13), 4, 1, 1900, "75-to-100", ceased_on="2021-01-01")
    person(number(14), 5, 1, 1901, "75-to-100")
    # F3 has a second way up to F0: through a UK company with no LEI. Its
    # number is written in lower case with a space, as filings sometimes are.
    corporate(number(3), 6, "zz 000020", "25-to-50")
    # That company's own holder is F0, whose number is a foreign one: matched
    # only in OpenSanctions' ownership record, so this link stays unresolved.
    corporate(number(20), 7, "HE000001", "75-to-100", "Cyprus")
    lines.append(
        {
            "company_number": number(20),
            "data": {
                "kind": "persons-with-significant-control-statement",
                "statement": "psc-exists-but-not-identified",
                "links": {"self": f"/company/{number(20)}/statement/fixture0008"},
            },
        }
    )
    lines.append({"data": {"kind": "totals#persons-of-significant-control-snapshot"}})
    (OUT / "psc.jsonl").write_text("".join(json.dumps(x) + "\n" for x in lines))


def sanctions() -> None:
    def owns(id: str, owner: str, asset: str, percentage: str) -> dict:
        owner, asset = f"NK-FIXTURE-{owner}", f"NK-FIXTURE-{asset}"
        return ent(id, "Ownership", owner=owner, asset=asset, percentage=percentage)

    def ent(id: str, schema: str, **props) -> dict:
        return {
            "id": id,
            "schema": schema,
            "datasets": ["fixture"],
            "properties": {k: v if isinstance(v, list) else [v] for k, v in props.items()},
        }

    rows = [
        # Matched by LEI.
        ent("NK-FIXTURE-F0", "Company", leiCode=lei("F0"), topics="sanction"),
        # Matched by company number.
        ent(
            "NK-FIXTURE-K1",
            "Company",
            registrationNumber=number(15),
            jurisdiction="gb",
            topics="sanction",
        ),
        # A sanctioned person, and one who is only a politically exposed one.
        ent("NK-FIXTURE-P9", "Person", topics="sanction"),
        ent("NK-FIXTURE-P8", "Person", topics="role.pep"),
        ent("NK-FIXTURE-H1", "Company", leiCode=lei("H1")),
        ent("NK-FIXTURE-E0", "Company", leiCode=lei("E0")),
        ent("NK-FIXTURE-Z20", "Company", registrationNumber=number(20), jurisdiction="gb"),
        ent(
            "NK-FIXTURE-O1",
            "Ownership",
            owner="NK-FIXTURE-P9",
            asset="NK-FIXTURE-H1",
            percentage="60",
        ),
        ent(
            "NK-FIXTURE-O2",
            "Ownership",
            owner="NK-FIXTURE-P8",
            asset="NK-FIXTURE-E0",
            percentage="100",
        ),
        ent(
            "NK-FIXTURE-O3",
            "Ownership",
            owner="NK-FIXTURE-F0",
            asset="NK-FIXTURE-Z20",
            percentage="80",
        ),
    ]
    (OUT / "entities.ftm.json").write_text("".join(json.dumps(r) + "\n" for r in rows))


if __name__ == "__main__":
    OUT.mkdir(exist_ok=True)
    level1()
    level2()
    exceptions()
    psc()
    sanctions()
    print(f"wrote {OUT}: {', '.join(sorted(p.name for p in OUT.iterdir()))}")
