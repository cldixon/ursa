"""Write the made-up input of the sample, ``sample/raw/``, and the answers
planted in it, ``sample/truth.json``. NOTHING HERE IS REAL.

The two Parquet files have the columns this use case expects of plane-text's
``ad-final-rules`` and ``aircraft`` (see README.md, "Assumed columns"). Every
value is invented, in ways that can't be mistaken for the real thing:

- AD numbers use biweekly periods 41 to 66. Real ones stop at 26 or 27.
- N-numbers start with N0. The FAA never issues a leading zero.
- Makes, models and companies are fictional, and no person is named.

The first part of ``ADS`` is written by hand: chains of known shape, and each
kind of bad row. The rest is filler from a fixed seed. This script knows the
true model of every aircraft and AD before it writes their messy text, so
``truth.json`` does not depend on ``normalize.py``, ``prep.py`` or Ursa.
``check_truth.py`` compares ``expected/`` with it.

Usage::

    python3 usecases/ad-chains/fixture.py [--ursa PATH] [--out DIR]

Standard library only, plus the ``ursa`` binary, which writes the Parquet.
"""

from __future__ import annotations

import argparse
import json
import random
import tempfile
from pathlib import Path

from prep import default_ursa, sql_path, ursa

HERE = Path(__file__).resolve().parent

MODELS = {
    "NORWICK": ["710-200", "710-300", "710-400", "720-100", "720-200"],
    "TARNFIELD": ["T12", "T12A", "T12B", "T18", "T18R", "T20"],
    "QUILLON": ["Q300-101", "Q300-102", "Q300-201", "Q400-401"],
    "VELMORA": ["V90", "V90A", "V100"],
    "BRACKWATER": ["BR44", "BR44-II", "BR66"],
}
# How the two sources spell each make.
AD_MAKES = {
    "NORWICK": ["The Norwick Aeroplane Company", "Norwick Aeroplane Company"],
    "TARNFIELD": [
        "Tarnfield Aircraft Company",
        "Harrowgate Aviation Inc. (Type Certificate Previously Held by Tarnfield Aircraft Company)",
    ],
    "QUILLON": ["Quillon Aviation S.A.S.", "Quillon"],
    "VELMORA": ["Velmora Industries, Ltd.", "VELMORA INDUSTRIES LTD"],
    "BRACKWATER": ["Brackwater Rotorcraft Corporation"],
}
REGISTRY_MAKES = {
    "NORWICK": ["NORWICK"],
    "TARNFIELD": ["TARNFIELD", "TARNFIELD AIRCRAFT CO"],
    "QUILLON": ["QUILLON", "QUILLON AVIATION SAS"],
    "VELMORA": ["VELMORA INDUSTRIES LTD"],
    "BRACKWATER": ["BRACKWATER"],
}
# How the registry spells a model, where it isn't the plain name.
REGISTRY_MODELS = {
    "710-200": ["710-2Q5", "710-200"],
    "710-300": ["710-3K7", "710-3H4", "710-300"],
    "710-400": ["710-4B1"],
    "720-100": ["720-1M2", "720-100"],
    "720-200": ["720-2M2"],
    "T12A": ["T12A", "T-12A", "t 12a"],
    "T18R": ["T18R", "T-18R"],
    "Q300-101": ["Q300-101", "Q300101"],
    "V90A": ["V90A", "V-90A"],
    "BR44-II": ["BR44 II", "BR44-II"],
}
# An AD's model text and the models it truly covers.
TEXTS = {
    "NORWICK": [
        ("Model 710-200, -300, and -400 series airplanes", ["710-200", "710-300", "710-400"]),
        ("Model 710-300 airplanes", ["710-300"]),
        ("710-300; 710-400", ["710-300", "710-400"]),
        ("Model 720-100 and -200 airplanes", ["720-100", "720-200"]),
        ("Model 720 series airplanes", ["720-100", "720-200"]),
    ],
    "TARNFIELD": [
        ("Model T12 series airplanes", ["T12", "T12A", "T12B"]),
        ("T12 airplanes", ["T12"]),
        ("Models T-12A and T-12B airplanes", ["T12A", "T12B"]),
        ("T18, T18R", ["T18", "T18R"]),
        ("Model T20 airplanes", ["T20"]),
    ],
    "QUILLON": [
        ("Model Q300-101, -102, and -201 airplanes", ["Q300-101", "Q300-102", "Q300-201"]),
        ("Q300", ["Q300-101", "Q300-102", "Q300-201"]),
        ("Model Q400-401 airplanes", ["Q400-401"]),
    ],
    "VELMORA": [
        ("Model V90 series airplanes", ["V90", "V90A"]),
        ("V100", ["V100"]),
        ("V90A", ["V90A"]),
    ],
    "BRACKWATER": [
        ("Model BR44 and BR44 II helicopters", ["BR44", "BR44-II"]),
        ("BR66", ["BR66"]),
        ("All helicopters", ["BR44", "BR44-II", "BR66"]),
    ],
}
SUBJECTS = [
    "Wing spar cracks",
    "Fuel pump wiring",
    "Rudder control rod",
    "Landing gear actuator",
    "Cabin pressure relief valve",
    "Engine mount bolts",
    "Pitot heat indication",
    "Door latch inspection",
    "Hydraulic line chafing",
    "Elevator trim tab",
]

NW, TA, QU, VE, BR = "NORWICK", "TARNFIELD", "QUILLON", "VELMORA", "BRACKWATER"
# By hand: number, make, index into TEXTS[make], subject, supersedes (as
# written), superseded_by (as written), and the true AD numbers it supersedes.
HAND = [
    # A: a straight chain of six ADs, five steps from newest to first. The
    # first is cited by its two-digit year.
    ("1987-41-02", NW, 1, "Aft bulkhead cracks", None, "1991-47-05", []),
    ("1991-47-05", NW, 1, "Aft bulkhead cracks", "87-41-02", "1996-52-11", ["1987-41-02"]),
    ("1996-52-11", NW, 2, "Aft bulkhead cracks", "AD 91-47-05", "2003-44-09", ["1991-47-05"]),
    ("2003-44-09", NW, 2, "Aft bulkhead cracks", "1996-52-11", "2011-60-03", ["1996-52-11"]),
    ("2011-60-03", NW, 0, "Aft bulkhead cracks", "2003-44-09", "2021-49-14", ["2003-44-09"]),
    ("2021-49-14", NW, 0, "Aft bulkhead cracks", "2011-60-03", None, ["2011-60-03"]),
    # B: seven ADs, two lines that merge: 2009-55-08 supersedes two ADs at
    # once. More history than A (six earlier ADs), but only four steps deep.
    ("1990-43-06", QU, 0, "Flap track wear", None, "1995-50-02", []),
    ("1995-50-02", QU, 0, "Flap track wear", "1990-43-06", "2002-42-10", ["1990-43-06"]),
    ("2002-42-10", QU, 0, "Flap track wear", "1995-50-02", "2009-55-08", ["1995-50-02"]),
    ("1998-46-13", QU, 2, "Flap actuator bolts", None, "2004-61-07", []),
    ("2004-61-07", QU, 2, "Flap actuator bolts", "1998-46-13", "2009-55-08", ["1998-46-13"]),
    (
        "2009-55-08",
        QU,
        1,
        "Flap tracks and actuators",
        "Supersedes AD 2002-42-10 and AD 2004-61-07",
        "2019-48-04",
        ["2002-42-10", "2004-61-07"],
    ),
    ("2019-48-04", QU, 1, "Flap tracks and actuators", "2009-55-08", None, ["2009-55-08"]),
    # C: a split: one AD superseded by two, one per model.
    ("2001-45-12", TA, 0, "Seat rail pins", None, "2010-51-01; 2012-58-06", []),
    ("2010-51-01", TA, 1, "Seat rail pins", "2001-45-12", None, ["2001-45-12"]),
    ("2012-58-06", TA, 2, "Seat rail pins", "2001-45-12", None, ["2001-45-12"]),
    # D and E: the link is written on one side only.
    ("2006-44-03", VE, 0, "Aileron cable wear", None, "2014-53-09", []),
    ("2014-53-09", VE, 0, "Aileron cable wear", None, None, ["2006-44-03"]),
    ("2007-57-02", BR, 0, "Tail rotor bearing", None, None, []),
    ("2016-46-08", BR, 0, "Tail rotor bearing", "2007-57-02", None, ["2007-57-02"]),
    # F: supersedes an AD the data does not have.
    ("1989-48-01", TA, 4, "Propeller governor", "72-41-09", None, ["1972-41-09"]),
    # G: superseded by an AD the data does not have, so not in force.
    ("2013-59-10", VE, 1, "Avionics fan", None, "2025-60-01", []),
    # H: a revision supersedes the AD it revises.
    ("1998-42-08", BR, 1, "Clutch shaft", None, "98-42-08 R1", []),
    ("1998-42-08R1", BR, 1, "Clutch shaft", "98-42-08", None, ["1998-42-08"]),
    # Bad rows. The links are errors, so each of these stands on its own.
    ("2005-63-04", TA, 3, "Vacuum pump", "2005-63-04", None, []),  # itself
    ("2008-47-07", TA, 3, "Vacuum pump hose", "2018-47-07", None, []),  # one not yet issued
    ("2018-47-07", TA, 3, "Vacuum pump drive", None, None, []),
    ("2015-65-05", NW, 3, "Oxygen mask", "See AMOC letter", None, []),  # no number
]
MISSING = ["1972-41-09", "2025-60-01"]
# 2025-60-01 supersedes 2013-59-10, on the word of the latter alone.
EXTRA_EDGES = [("2025-60-01", "2013-59-10")]
# ADs outside the pattern of TEXTS: number, make text, model text, true models.
ODD = [
    # Two that name models of more than one family, so they tie families together.
    (
        "2014-62-12",
        "Tarnfield Aircraft Company",
        "Models T12A, T18, and T20 airplanes",
        ["TARNFIELD T12A", "TARNFIELD T18", "TARNFIELD T20"],
    ),
    (
        "2016-64-15",
        "Norwick Aeroplane Company; Quillon Aviation S.A.S.",
        "Model 710-400 airplanes; Model Q300-201 airplanes",
        ["NORWICK 710-400", "QUILLON Q300-201"],
    ),
    # Three that reach no aircraft.
    (
        "2017-54-02",
        "Dunmarrow Engines PLC",
        "DM56-3 turbofan engines",
        ["DUNMARROW ENGINES DM56-3"],
    ),
    ("2020-43-06", "Norwick Aeroplane Company", "Model 700-100 airplanes", ["NORWICK 700-100"]),
    ("2022-45-11", "Tarnfield Aircraft Company", "Various; see paragraph (c) of the AD", []),
]
# Companies: name as the registry has it (two spellings of the first), owner
# type, and aircraft by model.
IMAGINARY = {"710-300": 3, "710-400": 1, "720-200": 1, "Q300-201": 2, "T20": 1, "BR66": 1}
OTHERS = [
    ("NOWHERE REGIONAL AIRWAYS LLC", "LLC", {"Q300-101": 4, "Q300-102": 3, "Q400-401": 1}),
    ("PRETEND AIR CARGO CORP", "Corporation", {"710-200": 4, "720-100": 3}),
    ("MADE-UP FLIGHT SCHOOL INC", "Corporation", {"T12": 3, "T12A": 3, "T18": 1}),
    ("PLACEHOLDER HELICOPTERS LLC", "LLC", {"BR44": 3, "BR44-II": 3, "BR66": 1}),
    ("EXAMPLE COUNTY SHERIFF", "Government", {"BR66": 2, "V100": 1}),
    ("FICTIONAL CHARTER CO", "Corporation", {"V90": 2, "V90A": 2, "V100": 1}),
]
INDIVIDUALS = 230  # aircraft whose owner is a person: no name, as plane-text withholds it


def add_filler(rng: random.Random, ads: list[dict], edges: set, truth: dict) -> None:
    """Chains of one to four ADs, each about one make and subject."""
    used = {a["ad_number"] for a in ads}
    for _ in range(110):
        make = rng.choice(list(TEXTS))
        text, models = rng.choice(TEXTS[make])
        subject = rng.choice(SUBJECTS)
        year = rng.randint(1985, 2010)
        prev = None
        for _ in range(rng.choice([1, 1, 1, 2, 2, 3, 4])):
            while True:
                n = f"{year}-{rng.randint(41, 66)}-{rng.randint(20, 50)}"
                if n not in used:
                    break
            used.add(n)
            ad = make_ad(n, rng.choice(AD_MAKES[make]), text, subject, prev, None)
            if prev:
                edges.add((n, prev))
                by_number = next(a for a in ads if a["ad_number"] == prev)
                by_number["superseded_by"] = n
            ads.append(ad)
            truth[n] = [f"{make} {m}" for m in models]
            prev, year = n, year + rng.randint(2, 6)


def make_ad(number: str, make: str, model: str, subject: str, sup, by) -> dict:
    year, biweek, seq = number.split("R")[0].split("-")
    # A date in the AD's own year, in number order within it.
    day = (int(biweek) - 41) * 13 + int(seq) // 6
    return {
        "ad_number": number.replace("R", " R"),
        "subject": subject,
        "effective_date": f"{year}-{day // 31 + 1:02d}-{day % 31 % 28 + 1:02d}",
        "make": make,
        "model": model,
        "supersedes": sup,
        "superseded_by": by,
    }


def build() -> tuple[list[dict], list[dict], dict]:
    rng = random.Random(113)
    ads, edges, applies = [], set(EXTRA_EDGES), {}
    for number, make, text, subject, sup, by, true in HAND:
        model, models = TEXTS[make][text]
        ads.append(make_ad(number, rng.choice(AD_MAKES[make]), model, subject, sup, by))
        edges |= {(number, old) for old in true}
        applies[number] = [f"{make} {m}" for m in models]
    for number, make, model, models in ODD:
        ads.append(make_ad(number, make, model, "Life-limited parts", None, None))
        applies[number] = models
    add_filler(rng, ads, edges, applies)
    # A second row for one AD: a correction published later.
    first = next(a for a in ads if a["ad_number"] == "2021-49-14")
    ads.append({**first, "subject": "Aft bulkhead cracks (correction)"})

    aircraft, fleet, owner = [], {}, {}

    def add(make: str, model: str, name: str | None, kind: str) -> None:
        n = f"N0{len(aircraft) + 1:04d}"
        aircraft.append(
            {
                "n_number": n,
                "make": rng.choice(REGISTRY_MAKES[make]),
                "model": rng.choice(REGISTRY_MODELS.get(model, [model])),
                "year_manufactured": rng.randint(1975, 2015),
                "owner_type": kind,
                "owner_name": name,
            }
        )
        fleet[n] = f"{make} {model}"
        if name:
            owner[n] = "IMAGINARY AIR LINES" if name.upper().startswith("IMAGINARY") else name

    make_for = {m: make for make, ms in MODELS.items() for m in ms}
    spell = 0
    for model, count in IMAGINARY.items():
        for _ in range(count):
            names = ("IMAGINARY AIR LINES INC", "Imaginary Air Lines, Inc.")
            add(make_for[model], model, names[spell % 2], "Corporation")
            spell += 1
    for name, kind, models in OTHERS:
        for model, count in models.items():
            for _ in range(count):
                add(make_for[model], model, name, kind)
    light = [m for mk in (TA, VE, BR) for m in MODELS[mk]]
    for _ in range(INDIVIDUALS):
        model = rng.choice(light)
        add(make_for[model], model, None, "Individual")
    # Two aircraft of a make no AD names.
    for _ in range(2):
        aircraft.append(
            {
                "n_number": f"N0{len(aircraft) + 1:04d}",
                "make": "HOMEBUILT EXAMPLE",
                "model": "HX-1",
                "year_manufactured": 2001,
                "owner_type": "Individual",
                "owner_name": None,
            }
        )
    superseded = {old for _, old in edges}
    truth = {
        "note": "Planted by fixture.py. Invented data.",
        "ads": len(applies),
        "missing_ads": MISSING,
        "supersedes": sorted(map(list, edges)),
        "in_force": sorted(set(applies) - superseded),
        "applies_to": {k: sorted(v) for k, v in sorted(applies.items())},
        "aircraft": len(aircraft),
        "aircraft_model": fleet,
        "aircraft_company": owner,
        "chosen_ad": "2019-48-04",
        "chosen_operator": "IMAGINARY AIR LINES",
        "rejected_links": ["2005-63-04", "2008-47-07", "2015-65-05"],
        "unmatched_ads": ["2022-45-11"],
        "bridging_ads": ["2014-62-12", "2016-64-15"],
    }
    rng.shuffle(ads)
    return ads, aircraft, truth


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--ursa", default=default_ursa())
    ap.add_argument("--out", type=Path, default=HERE / "sample")
    a = ap.parse_args()
    ads, aircraft, truth = build()
    raw = a.out / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="ad-chains-") as work:
        for name, rows in (("ads", ads), ("aircraft", aircraft)):
            with open(Path(work) / f"{name}.ndjson", "w") as f:
                f.writelines(json.dumps(r) + "\n" for r in rows)
        w = sql_path(Path(work))
        ursa(
            a.ursa,
            f"""
COPY (SELECT ad_number, subject, CAST(effective_date AS DATE) AS effective_date, make, model,
             supersedes, superseded_by
      FROM '{w}/ads.ndjson') TO '{sql_path(raw)}/ad-final-rules.parquet';
COPY (SELECT n_number, make, model, CAST(year_manufactured AS INTEGER) AS year_manufactured,
             owner_type, owner_name
      FROM '{w}/aircraft.ndjson') TO '{sql_path(raw)}/aircraft.parquet';""",
        )
    (a.out / "truth.json").write_text(json.dumps(truth, indent=1) + "\n")
    print(f"wrote {a.out}: {len(ads)} AD rows, {len(aircraft)} aircraft, all invented")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
