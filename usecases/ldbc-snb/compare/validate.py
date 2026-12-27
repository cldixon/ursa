"""Check the fourteen interactive reads against LDBC's own expected answers.

LDBC publishes, for its Interactive v1 data sets, a file of operations with the
answers its Neo4j reference implementation gave. Reads are mixed with inserts,
so an answer holds only once every insert above it has been made. This script

1. loads ``prep.py --size interactive``'s tables into DuckDB,
2. walks the file, making each insert,
3. at each of the first ``--rounds`` rounds (a round asks IC1 to IC14 once),
   runs the plain-SQL oracle (``duckdb/``) with that round's parameters, and
4. at ``--ursa-rounds`` rounds spread over the walk, writes the tables out as
   they then are and runs Ursa's ``queries/`` on them too.

Every answer is compared with LDBC's. What the file leaves open is not
compared: the order of a person's e-mails, languages, schools and jobs (IC1),
of tags inside a row (IC12) and of paths with the same weight (IC14).

Usage::

    .venv/bin/python compare/validate.py --out /tmp/snb-validate \\
        [--rounds 100] [--ursa-rounds 5] [--ursa PATH] [--memory-limit 3GB]

Needs ``duckdb`` in the Python that runs it. Exits 1 on any difference.
"""

from __future__ import annotations

import argparse
import csv
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from datetime import UTC, date, datetime, timedelta
from pathlib import Path

HERE = Path(__file__).resolve().parent
USECASE = HERE.parent
sys.path.insert(0, str(USECASE.parent / "_runner"))

from ursa_runner import run_ursa  # noqa: E402

FILES = {
    int(q.stem.split("-ic")[1].split("-")[0]): q.stem
    for q in sorted((USECASE / "queries").glob("*-ic*.sql"))
    if not q.stem.startswith(("15-", "28-"))
}


def at(ms: int) -> datetime:
    return datetime.fromtimestamp(ms / 1000, UTC).replace(tzinfo=None)


def day(ms: int) -> date:
    return at(ms).date()


# How an operation is told apart: by a parameter only it has. Then our
# parameter columns for it.
READS = {
    "personIdQ1": (1, lambda p: {"person": p["personIdQ1"], "first_name": p["firstName"]}),
    "personIdQ2": (2, lambda p: {"person": p["personIdQ2"], "max_date": at(p["maxDate"])}),
    "personIdQ3": (
        3,
        lambda p: {
            "person": p["personIdQ3"],
            "start": at(p["startDate"]),
            "end": at(p["startDate"]) + timedelta(days=p["durationDays"]),
            "country_x": p["countryXName"],
            "country_y": p["countryYName"],
        },
    ),
    "personIdQ4": (
        4,
        lambda p: {
            "person": p["personIdQ4"],
            "start": at(p["startDate"]),
            "end": at(p["startDate"]) + timedelta(days=p["durationDays"]),
        },
    ),
    "personIdQ5": (5, lambda p: {"person": p["personIdQ5"], "min_date": at(p["minDate"])}),
    "personIdQ6": (6, lambda p: {"person": p["personIdQ6"], "tag": p["tagName"]}),
    "personIdQ7": (7, lambda p: {"person": p["personIdQ7"]}),
    "personIdQ8": (8, lambda p: {"person": p["personIdQ8"]}),
    "personIdQ9": (9, lambda p: {"person": p["personIdQ9"], "max_date": at(p["maxDate"])}),
    "personIdQ10": (10, lambda p: {"person": p["personIdQ10"], "month": p["month"]}),
    "personIdQ11": (
        11,
        lambda p: {
            "person": p["personIdQ11"],
            "country": p["countryName"],
            "before_year": p["workFromYear"],
        },
    ),
    "personIdQ12": (12, lambda p: {"person": p["personIdQ12"], "tag_class": p["tagClassName"]}),
    "person1IdQ13StartNode": (
        13,
        lambda p: {"person1": p["person1IdQ13StartNode"], "person2": p["person2IdQ13EndNode"]},
    ),
    "person1IdQ14StartNode": (
        14,
        lambda p: {"person1": p["person1IdQ14StartNode"], "person2": p["person2IdQ14EndNode"]},
    ),
}


def orgs(rows: list[dict], year: str) -> str:
    return ";".join(
        sorted(f"{r['organizationName']}|{r[year]}|{r['placeName']}" for r in rows or [])
    )


def expected(n: int, answer: object) -> list[list]:
    """LDBC's answer as our query's rows."""
    if n == 13:
        return [[answer["shortestPathLength"]]]
    person = ("personId", "personFirstName", "personLastName")
    keys = {
        2: (*person, "messageId", "messageContent", "messageCreationDate"),
        3: (*person, "xCount", "yCount", "count"),
        4: ("tagName", "postCount"),
        5: ("forumTitle", "postCount"),
        6: ("tagName", "postCount"),
        7: (
            *person,
            "likeCreationDate",
            "messageId",
            "messageContent",
            "minutesLatency",
            "isNew",
        ),
        8: (*person, "commentCreationDate", "commentId", "commentContent"),
        9: (*person, "messageId", "messageContent", "messageCreationDate"),
        10: (*person, "commonInterestScore", "personGender", "personCityName"),
        11: (*person, "organizationName", "organizationWorkFromYear"),
    }
    if n == 1:
        return [
            [
                r["friendId"],
                r["friendLastName"],
                r["distanceFromPerson"],
                day(r["friendBirthday"]),
                r["friendCreationDate"],
                r["friendGender"],
                r["friendBrowserUsed"],
                r["friendLocationIp"],
                ";".join(sorted(r["friendEmails"])),
                ";".join(sorted(r["friendLanguages"])),
                r["friendCityName"],
                orgs(r["friendUniversities"], "year"),
                orgs(r["friendCompanies"], "year"),
            ]
            for r in answer
        ]
    if n == 12:
        return [
            [*(r[k] for k in person), ";".join(sorted(r["tagNames"])), r["replyCount"]]
            for r in answer
        ]
    if n == 14:
        rows = [[";".join(map(str, r["personIdsInPath"])), r["pathWeight"]] for r in answer]
        return sorted(rows, key=lambda r: (-r[1], r[0]))
    return [[r[k] for k in keys[n]] for r in answer]


def plain(v: object) -> str:
    """One text form for LDBC's JSON, DuckDB's Python values and Ursa's CSV."""
    if v is None:
        return ""
    if isinstance(v, bool):
        return str(v).lower()
    if isinstance(v, datetime):
        return str(int(v.replace(tzinfo=UTC).timestamp() * 1000 + 0.5))
    if isinstance(v, float):
        return f"{v:.6f}"
    return str(v)


TIMES = {1: (4,), 2: (5,), 7: (3,), 8: (3,), 9: (5,)}


def ours(n: int, rows: list[list]) -> list[list[str]]:
    """Our rows, with the parts LDBC leaves open put in the same order."""
    out = []
    for row in rows:
        r = [plain(v) for v in row]
        for i in TIMES.get(n, ()):
            if "T" in r[i]:
                r[i] = plain(datetime.fromisoformat(r[i]))
        if n == 1:
            for i in (8, 9, 11, 12):
                r[i] = ";".join(sorted(r[i].split(";")))
        if n == 5:
            r = r[1:]  # LDBC's answer has the forum's title but not its id
        if n == 14:
            r[1] = f"{float(r[1]):.6f}"
        out.append(r)
    return out


def insert(con, op: dict) -> str:
    """Make one of the file's eight inserts. Returns its kind."""

    def add(table: str, rows: list[tuple]) -> None:
        if rows:
            marks = ", ".join("?" * len(rows[0]))
            con.executemany(f"INSERT INTO {table} VALUES ({marks})", rows)

    made = at(op.get("creationDate") or op["joinDate"])
    if "joinDate" in op:
        add("has_member", [(op["forumId"], op["personId"], made)])
        return "membership"
    if "authorPersonId" in op:
        post = "forumId" in op
        message = op["postId"] if post else op["commentId"]
        parent = None if post else max(op["replyToPostId"], op["replyToCommentId"])
        add(
            "message",
            [
                (
                    message,
                    post,
                    made,
                    (op.get("imageFile") or None),
                    op["content"] or None,
                    op["length"],
                    (op.get("language") or None),
                    op["authorPersonId"],
                    op["countryId"],
                    op.get("forumId"),
                    parent,
                )
            ],
        )
        add("has_tag", [(message, t) for t in op["tagIds"]])
        return "post" if post else "comment"
    if "forumTitle" in op:
        add("forum", [(op["forumId"], op["forumTitle"], made, op["moderatorPersonId"])])
        return "forum"
    if "person1Id" in op:
        a, b = op["person1Id"], op["person2Id"]
        add("knows", [(a, b, made), (b, a, made)])
        return "friendship"
    if "birthday" in op:
        person = op["personId"]
        names = (op["personFirstName"], op["personLastName"], op["gender"])
        lists = (";".join(op["languages"]), ";".join(op["emails"]))
        row = (person, *names, day(op["birthday"]), made, op["locationIp"], op["browserUsed"])
        add("person", [(*row, *lists, op["cityId"])])
        add("has_interest", [(person, t) for t in op["tagIds"]])
        add("study_at", [(person, o["organizationId"], o["year"]) for o in op["studyAt"]])
        add("work_at", [(person, o["organizationId"], o["year"]) for o in op["workAt"]])
        return "person"
    add("likes", [(op["personId"], op.get("postId") or op["commentId"], made)])
    return "like"


def rounds(path: Path):
    """The file's lines as ('insert', op) or ('round', {n: (parameters, answer)}).
    A round is yielded only if no insert came between its reads."""
    reads: dict[int, tuple[dict, object]] = {}
    with open(path, encoding="utf-8") as f:
        for line in f:
            op, end = json.JSONDecoder().raw_decode(line)
            found = next((k for k in READS if k in op), None)
            if found:
                n, names = READS[found]
                reads[n] = (
                    {f"ic{n}_{k}": v for k, v in names(op).items()},
                    json.loads(line[end + 1 :]),
                )
                if len(reads) == len(READS):
                    yield "round", reads
                    reads = {}
            elif line[end + 1 :].strip() == '"-1"':
                reads = {}
                yield "insert", op


def set_params(con, reads: dict) -> None:
    values = {k: v for params, _ in reads.values() for k, v in params.items()}
    # The parameter keeps its column's type.
    con.execute(
        "CREATE OR REPLACE TABLE params AS SELECT * REPLACE ("
        + ", ".join(f"(SELECT ${k} FROM (SELECT 1))::{types(con)[k]} AS {k}" for k in values)
        + ") FROM first_params",
        values,
    )


def types(con, cache: dict = {}) -> dict[str, str]:  # noqa: B006
    if not cache:
        cache.update({r[0]: r[1] for r in con.execute("DESCRIBE first_params").fetchall()})
    return cache


def differ(n: int, answer: object, rows: list[list]) -> str | None:
    want, got = [[plain(v) for v in r] for r in expected(n, answer)], ours(n, rows)
    if want == got:
        return None
    if len(want) != len(got):
        return f"{len(got)} rows, LDBC has {len(want)}"
    i = next(i for i, (x, y) in enumerate(zip(got, want, strict=True)) if x != y)
    return f"row {i + 1}: {got[i]}, LDBC has {want[i]}"


def ursa_round(con, reads: dict, a: argparse.Namespace) -> dict[int, dict]:
    out = {}
    with tempfile.TemporaryDirectory(prefix="snb-validate-", dir=a.out) as work:
        data, db = Path(work) / "data", Path(work) / "v.ursa"
        data.mkdir()
        for (t,) in con.execute("SELECT table_name FROM duckdb_tables()").fetchall():
            if t != "first_params":
                con.execute(f"COPY {t} TO '{data / t}.parquet' (FORMAT parquet)")
        setup = (USECASE / "setup.sql").read_text().replace("{data}", data.as_posix())
        r, _ = run_ursa(a.ursa, db, setup, a.timeout)
        if r.status != "ok":
            sys.exit(f"validate.py: setup.sql failed:\n{r.error}")
        for n, (_, answer) in sorted(reads.items()):
            sql = (USECASE / "queries" / f"{FILES[n]}.sql").read_text()
            r, text = run_ursa(a.ursa, db, sql, a.timeout)
            rec = {"status": r.status, "wall_s": r.wall_s}
            if r.status == "ok":
                rec["difference"] = differ(n, answer, list(csv.reader(io.StringIO(text)))[1:])
            else:
                rec["error"] = r.error
            out[n] = rec
            said = rec.get("difference") or ("same as LDBC" if r.status == "ok" else r.status)
            print(f"  ursa {FILES[n]:34} {r.wall_s:7.2f} s  {said}", flush=True)
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    cache = (
        Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "ldbc-snb"
    )
    ap.add_argument("--data", type=Path, default=cache / "interactive-sf1")
    ap.add_argument(
        "--validation",
        type=Path,
        default=cache / "raw" / "interactive-validation" / "validation_params-sf1.csv",
    )
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--rounds", type=int, default=100, help="for the oracle (default 100)")
    ap.add_argument("--ursa-rounds", type=int, default=5, help="for Ursa (default 5)")
    ap.add_argument("--ursa", default=shutil.which("ursa") or "ursa")
    ap.add_argument("--timeout", type=float, default=600)
    ap.add_argument("--memory-limit", default="3GB")
    a = ap.parse_args()
    import duckdb

    a.out.mkdir(parents=True, exist_ok=True)
    con = duckdb.connect()
    con.execute(f"SET memory_limit = '{a.memory_limit}'; SET threads = 2")
    for f in sorted(a.data.glob("*.parquet")):
        name = "first_params" if f.stem == "params" else f.stem
        con.execute(f"CREATE TABLE {name} AS FROM '{f.as_posix()}'")
    every = max(a.rounds // max(a.ursa_rounds, 1), 1)
    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    print(f"validating against {a.validation.name} with {version}", flush=True)
    inserts: dict[str, int] = {}
    oracle = {n: {"asked": 0, "with_rows": 0, "differences": []} for n in FILES}
    ursa: list[dict] = []
    done, t0 = 0, time.monotonic()
    for kind, x in rounds(a.validation):
        if kind == "insert":
            made = insert(con, x)
            inserts[made] = inserts.get(made, 0) + 1
            continue
        done += 1
        set_params(con, x)
        for n, (params, answer) in sorted(x.items()):
            rows = con.execute((HERE / "duckdb" / f"{FILES[n]}.sql").read_text()).fetchall()
            rec = oracle[n]
            rec["asked"] += 1
            rec["with_rows"] += bool(expected(n, answer))
            if d := differ(n, answer, [list(r) for r in rows]):
                rec["differences"].append({"round": done, "what": d, "params": str(params)})
        if a.ursa_rounds and (done - 1) % every == 0 and len(ursa) < a.ursa_rounds:
            print(f"round {done}, after {sum(inserts.values())} inserts", flush=True)
            ursa.append(
                {
                    "round": done,
                    "inserts": sum(inserts.values()),
                    "with_rows": [n for n in x if expected(n, x[n][1])],
                    "reads": ursa_round(con, x, a),
                }
            )
        if done == a.rounds:
            break
    lines = [
        "## LDBC SNB interactive reads against LDBC's expected answers",
        "",
        f"- Data: LDBC's Interactive v1 data set, scale factor 1, and `{a.validation.name}`",
        f"- Versions: {version}, duckdb {duckdb.__version__}",
        f"- {done} rounds; inserts made on the way: "
        + ", ".join(f"{v} {k}" for k, v in sorted(inserts.items())),
        "",
        "Each cell is answers equal to LDBC's, of answers asked for."
        " `With rows` counts LDBC's answers that are not empty.",
        "",
        "| Read | Oracle (DuckDB SQL) | With rows | Ursa | With rows | Ursa, slowest |",
        "|---|---:|---:|---:|---:|---:|",
    ]
    bad = 0
    for n, rec in sorted(oracle.items()):
        ran = [u["reads"][n] for u in ursa]
        good = sum(r["status"] == "ok" and not r["difference"] for r in ran)
        rows = sum(n in u["with_rows"] for u in ursa)
        right = rec["asked"] - len(rec["differences"])
        bad += len(rec["differences"]) + len(ran) - good
        slow = f"{max(r['wall_s'] for r in ran):.2f} s" if ran else "-"
        lines.append(
            f"| IC{n} | {right} of {rec['asked']} | {rec['with_rows']} | {good} of {len(ran)} |"
            f" {rows} | {slow} |"
        )
    (a.out / "summary.md").write_text("\n".join(lines) + "\n")
    body = {"inserts": inserts, "oracle": oracle, "ursa": ursa, "ursa_version": version}
    (a.out / "results.json").write_text(json.dumps(body, indent=2, default=str) + "\n")
    print("\n".join(lines))
    print(f"wrote {a.out / 'summary.md'} in {time.monotonic() - t0:.0f} s")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
