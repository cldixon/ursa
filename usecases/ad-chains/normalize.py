"""Turn the free text of airworthiness directives and of the aircraft registry
into one spelling of AD numbers, makes, models and company names.

``makes.csv`` maps a manufacturer's names to one make (after upper-casing and
dropping punctuation and legal endings such as "Inc."); a name that is not in
it stands for itself. The rows marked ``fixture`` are the invented makes of the
committed sample; the rows marked ``real`` were written from general knowledge
of how the FAA writes these names and have not been run against real data.

Run this file for its self-test: ``python3 usecases/ad-chains/normalize.py``.
"""

from __future__ import annotations

import csv
import re
from pathlib import Path

LEGAL = {
    *("INC", "INCORPORATED", "LLC", "LTD", "LIMITED", "CORP", "CORPORATION", "CO", "COMPANY"),
    *("GMBH", "SA", "SAS", "AG", "LP", "SPA", "PLC"),
}
AD_NUMBER = re.compile(r"(?<![\d-])(\d{4}|\d{2})-(\d{2})-(\d{2,3})(?!\d)(?:\s*-?\s*R(\d+))?", re.I)
NOISE = re.compile(
    r"\b(MODELS?|AIRPLANES?|HELICOPTERS?|ROTORCRAFT|AIRCRAFT|ENGINES?|TURBOFAN|CERTIFICATED)\b"
)


def load_makes() -> dict[str, tuple[str, str]]:
    with open(Path(__file__).resolve().parent / "makes.csv", newline="") as f:
        return {r["name"]: (r["make"], r["model_rule"]) for r in csv.DictReader(f)}


MAKES = load_makes()
RULES = {make: rule for make, rule in MAKES.values() if rule}


def ad_numbers(text: object) -> list[str]:
    """Every AD number in ``text`` (a string, a list of them, or None), as
    YYYY-BB-NN or YYYY-BB-NNRn. A two-digit year is 19YY: the FAA has written
    four digits since 2000."""
    if text is None:
        return []
    if isinstance(text, list):
        return list(dict.fromkeys(n for t in text for n in ad_numbers(t)))
    out = []
    for y, b, s, r in AD_NUMBER.findall(str(text)):
        year = y if len(y) == 4 else f"19{y}"
        out.append(f"{year}-{b}-{s}" + (f"R{int(r)}" if r else ""))
    return list(dict.fromkeys(out))


def ad_key(number: str) -> tuple[int, int, int, int]:
    """Order of issue: year, biweekly period, sequence, revision."""
    base, _, rev = number.partition("R")
    y, b, s = base.split("-")
    return int(y), int(b), int(s), int(rev or 0)


def company(text: str) -> str:
    """A company name in one spelling: upper case, no punctuation, no legal
    ending, no leading THE."""
    words = re.sub(r"[^A-Z0-9 ]+", " ", text.upper().replace(".", "").replace("'", "")).split()
    if words[:1] == ["THE"]:
        words = words[1:]
    while len(words) > 1 and words[-1] in LEGAL:
        words.pop()
    return " ".join(words)


def make_of(text: str, model: str = "") -> str:
    """The make of a manufacturer's name. "X (Type Certificate Previously Held
    by Y)" is Y, the name the registry has for most of the fleet."""
    names = [text]
    held = re.search(r"PREVIOUSLY HELD BY\s+(.+?)\)?\s*$", text, re.I)
    if held:
        names = held.group(1).split(";")
    names = [n for n in map(company, names) if n]
    for n in names:
        if n in MAKES:
            return MAKES[n][0]
    first = names[0] if names else ""
    if first == "TEXTRON AVIATION" and model:
        # One company, two families: 172S and T206H are Cessnas, B300 a Beech.
        return "CESSNA" if re.match(r"T?\d", model.strip().upper()) else "BEECH"
    return first


def model_of(make: str, text: str) -> str:
    """One spelling of a model: upper case, spaces as hyphens, none between a
    leading letter prefix and its number (PA-28-140 is PA28-140). For makes
    with the customer-code rule, 737-3H4 is 737-300."""
    t = re.sub(r"\s*-\s*", "-", " ".join(text.upper().split()))
    t = re.sub(r"[^A-Z0-9-]+", "-", t).strip("-")
    t = re.sub(r"^([A-Z]+)-(?=\d)", r"\1", t)
    if RULES.get(make) == "customer-code":
        t = re.sub(r"^(7\d\d)-(\d)[0-9A-Z]{2}([A-Z]*)$", r"\1-\g<2>00\3", t)
    return t


def squash(model: str) -> str:
    return model.replace("-", "")


def model_terms(make: str, text: str) -> list[tuple[str, bool]] | None:
    """The models an AD's text names, as (model, whether the text says
    "series"). ``[("*", True)]`` is every model of the make. None when the text
    can't be read as a list of models: it is reported, never guessed."""
    out: list[tuple[str, bool]] = []
    for part in re.split(r";", text.upper()):
        series = bool(re.search(r"\bSERIES\b", part))
        bare = " ".join(NOISE.sub(" ", re.sub(r"\bSERIES\b", " ", part)).split())
        if re.fullmatch(r"ALL|", bare):
            if bare or (text.strip() and "ALL" in part):
                out.append(("*", True))
            continue
        base = ""
        for raw in re.split(r",|\bAND\b|\bOR\b|&", bare):
            term = raw.strip(" .")
            if not term:
                continue
            if term.startswith("-") and base:
                term = base + term
            if not re.search(r"\d", term) or len(term.split()) > 3 or "THROUGH" in term:
                return None
            model = model_of(make, term)
            out.append((model, series))
            base = model.rsplit("-", 1)[0] if "-" in model else model
    return list(dict.fromkeys(out)) or None


def in_family(model: str, family: str) -> bool:
    """T12 and T12A are of family T12; T120 is not."""
    return model == family or (model.startswith(family) and not model[len(family)].isdigit())


def self_test() -> None:
    assert ad_numbers("Supersedes AD 98-14-07 and AD 2004-05-11 R2.") == [
        "1998-14-07",
        "2004-05-11R2",
    ]
    assert ad_numbers(["2019-01-02", "2019-01-02"]) == ["2019-01-02"]
    assert ad_numbers("Docket FAA-2019-0123-22-04") == []
    assert ad_key("1998-14-07") < ad_key("2004-05-11") < ad_key("2004-05-11R1")
    assert make_of("The Boeing Company") == make_of("BOEING") == "BOEING"
    assert make_of("Airbus SAS") == make_of("AIRBUS INDUSTRIE") == "AIRBUS"
    assert (
        make_of(
            "Textron Aviation Inc. (Type Certificate Previously Held by Cessna Aircraft Company)"
        )
        == "CESSNA"
    )
    assert make_of("TEXTRON AVIATION INC", "T206H") == "CESSNA"
    assert make_of("TEXTRON AVIATION INC", "B300") == "BEECH"
    assert make_of("Some Unlisted Works, Ltd.") == "SOME UNLISTED WORKS"
    for text, want in {
        "737-3H4": "737-300",
        "737-823": "737-800",
        "737-8": "737-8",
        "737-200C": "737-200C",
        "777-222ER": "777-200ER",
    }.items():
        assert model_of("BOEING", text) == want, text
    assert model_of("PIPER", "PA-28-140") == model_of("PIPER", "pa 28 140") == "PA28-140"
    assert model_of("AIRBUS", "A320-232") == "A320-232"
    assert model_terms("BOEING", "Model 737-100, -200, -200C, and -300 series airplanes") == [
        ("737-100", True),
        ("737-200", True),
        ("737-200C", True),
        ("737-300", True),
    ]
    assert model_terms("AIRBUS", "Model A320-211, -212 and A321-111 airplanes") == [
        ("A320-211", False),
        ("A320-212", False),
        ("A321-111", False),
    ]
    assert model_terms("X", "All airplanes") == [("*", True)]
    assert model_terms("X", "Various; see the AD") is None
    assert in_family("172S", "172") and in_family("A320-232", "A320")
    assert not in_family("T120", "T12")
    print("normalize.py: self-test ok")


if __name__ == "__main__":
    self_test()
