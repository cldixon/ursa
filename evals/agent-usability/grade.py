#!/usr/bin/env python3
"""Grade one agent's workspace against cases.toml.

    python3 evals/agent-usability/grade.py WORKSPACE [--ursa PATH] [--json OUT]

Reads WORKSPACE/answers.json (one object per case id) and checks the files some
cases ask for by running `ursa` on them. Prints a Markdown scorecard. Python 3.11+,
standard library only.
"""

import argparse
import json
import math
import shutil
import subprocess
import sys
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent


def find_ursa(given):
    if given:
        return given
    on_path = shutil.which("ursa")
    if on_path:
        return on_path
    built = HERE.parent.parent / "target" / "release" / "ursa"
    if built.exists():
        return str(built)
    sys.exit("grade.py: no ursa binary (put it on PATH, build it, or pass --ursa)")


def run_ursa(ursa, ws, *args):
    p = subprocess.run([ursa, *args], cwd=ws, capture_output=True, text=True, timeout=120)
    return p.returncode, p.stdout, p.stderr


def norm(v):
    return v.strip() if isinstance(v, str) else v


def check_value(kind, got, want):
    """Return (ok, note)."""
    if got is None:
        return False, "missing"
    if kind == "exact":
        if isinstance(want, (int, float)) and isinstance(got, (int, float)):
            return got == want, ""
        return norm(got) == norm(want), ""
    if kind == "ordered":
        return [norm(x) for x in got] == [norm(x) for x in want], ""
    if kind == "set":
        return {norm(x) for x in got} == {norm(x) for x in want}, ""
    if kind == "edges":

        def as_set(es):
            return {frozenset(norm(x) for x in e) for e in es}

        return as_set(got) == as_set(want), ""
    if kind.startswith("num:"):
        tol = float(kind[4:])
        try:
            return math.isclose(float(got), float(want), abs_tol=tol), ""
        except (TypeError, ValueError):
            return False, "not a number"
    if kind.startswith("contains:"):
        return kind[9:].lower() in str(got).lower(), ""
    raise ValueError(f"unknown check {kind}")


def check_file(kind, name, ws, ursa, expected):
    path = ws / name
    if not path.exists():
        return False, f"{name} not found"
    if kind == "file:runs":
        code, _, err = run_ursa(ursa, ws, "-f", name)
        return code == 0, err.strip()[:200]
    if kind == "file:db":
        code, out, err = run_ursa(
            ursa,
            ws,
            name,
            "--readonly",
            "--format",
            "json",
            "-c",
            "SELECT count(*) AS n FROM club.nodes",
        )
        if code != 0:
            return False, err.strip()[:200]
        n = json.loads(out)[0]["n"]
        return n == expected.get("nodes", 34), f"club.nodes has {n} rows"
    if kind == "file:script":
        code, out, err = run_ursa(ursa, ws, "club.ursa", "--readonly", "-f", name)
        if code != 0:
            return False, err.strip()[:200]
        return "33" in out, "ran"
    if kind == "file:parquet":
        code, out, err = run_ursa(ursa, ws, "--format", "json", "-c", f"SELECT * FROM '{name}'")
        if code != 0:
            return False, err.strip()[:200]
        rows = json.loads(out)
        cols = set(rows[0]) if rows else set()
        need = {"id", "degree", "pagerank", "community"}
        if not need <= cols:
            return False, f"columns {sorted(cols)}"
        valjean = [r for r in rows if r["id"] == "Valjean"]
        pr_sum = sum(r["pagerank"] for r in rows)
        ok = (
            len(rows) == 77
            and valjean
            and valjean[0]["degree"] == 36
            and math.isclose(pr_sum, 1.0, abs_tol=0.01)
        )
        vd = valjean[0]["degree"] if valjean else None
        return ok, f"{len(rows)} rows, Valjean degree {vd}, pagerank sum {pr_sum:.3f}"
    raise ValueError(f"unknown file check {kind}")


def grade(ws, ursa):
    cases = tomllib.loads((HERE / "cases.toml").read_text())["case"]
    answers_path = ws / "answers.json"
    answers = json.loads(answers_path.read_text()) if answers_path.exists() else {}
    results = []
    for case in cases:
        ans = answers.get(case["id"]) or {}
        checks = []
        for key, kind in case["check"].items():
            if kind.startswith("file:"):
                ok, note = check_file(kind, key, ws, ursa, case["expected"])
            else:
                ok, note = check_value(kind, ans.get(key), case["expected"].get(key))
                if not ok and not note:
                    note = f"got {json.dumps(ans.get(key))}"
            checks.append({"key": key, "ok": ok, "note": note})
        passed = all(c["ok"] for c in checks)
        results.append(
            {
                "id": case["id"],
                "level": case["level"],
                "pass": passed,
                "answered": bool(ans),
                "checks": checks,
            }
        )
    return results


def scorecard(results):
    n = sum(r["pass"] for r in results)
    lines = [
        f"**{n} of {len(results)} cases pass**",
        "",
        "| Case | Level | Result | Notes |",
        "|---|---|---|---|",
    ]
    for r in results:
        status = "pass" if r["pass"] else ("fail" if r["answered"] else "no answer")
        notes = "; ".join(f"{c['key']}: {c['note']}" for c in r["checks"] if not c["ok"])
        lines.append(f"| {r['id']} | {r['level']} | {status} | {notes} |")
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("workspace", type=Path)
    ap.add_argument("--ursa")
    ap.add_argument("--json", type=Path, help="also write the results as JSON")
    a = ap.parse_args()
    results = grade(a.workspace.resolve(), find_ursa(a.ursa))
    print(scorecard(results))
    if a.json:
        a.json.write_text(json.dumps(results, indent=2) + "\n")
    sys.exit(0 if all(r["pass"] for r in results) else 1)


if __name__ == "__main__":
    main()
