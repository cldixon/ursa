"""Turn round 10's results into Markdown tables.

    python3 report10.py RESULTS_DIR                  every table, to stdout
    python3 report10.py RESULTS_DIR --fill REPORT.md put them in the report, in place

``RESULTS_DIR`` has ``results.jsonl`` and ``meta.json`` (what ``bench-cloud.sh
results RUN_ID`` downloads). ``--fill`` replaces what is between a pair of
``<!-- round10:NAME -->`` and ``<!-- /round10:NAME -->`` comments, so it can be run
again on a report that has text around the tables. The earlier figures are in
``baseline.json``. Standard library only.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import re
import statistics
import sys
from collections.abc import Callable
from pathlib import Path

HERE = Path(__file__).resolve().parent
Runs = dict[str, list[dict]]  # a step's runs, in order


def load(results: Path) -> Runs:
    last: dict[tuple[str, int], dict] = {}
    for line in (results / "results.jsonl").read_text().splitlines():
        try:
            r = json.loads(line)
        except ValueError:
            continue
        last.pop((r["step"], r["run"]), None)
        last[r["step"], r["run"]] = r
    out: Runs = {}
    for (step, _), r in last.items():
        out.setdefault(step, []).append(r)
    for runs in out.values():
        runs.sort(key=lambda r: r["run"])
    return out


# --- cells ------------------------------------------------------------------------


def secs(v: float | None) -> str:
    if v is None:
        return ""
    return f"{v:,.0f}" if v >= 100 else f"{v:.1f}" if v >= 10 else f"{v:.2f}"


def gb(v: float | None) -> str:
    return f"{v / 1e9:.2f}" if v else ""


def ok(runs: list[dict]) -> list[dict]:
    return [r for r in runs if r["status"] == "ok"]


def walls(runs: list[dict]) -> str:
    """Each run's time, or what became of it."""
    said = []
    for r in runs:
        if r["status"] == "ok":
            said.append(secs(r["wall_s"]))
        elif r["status"] == "timeout":
            said.append(f"did not finish in {r['timeout_s']:g} s")
        else:
            said.append(f"**{r['status']}**")
    return " / ".join(said) if len(set(said)) > 1 or len(said) < 3 else said[0]


def cores(r: dict) -> str:
    return f"{(r['user_s'] + r['sys_s']) / r['wall_s']:.1f}" if r.get("wall_s") else ""


def peak(runs: list[dict], key: str) -> str:
    return gb(max((r.get(key) or 0 for r in runs), default=0))


def answer(runs: list[dict], width: int = 60) -> str:
    for r in ok(runs):
        rows = r.get("answer", [])[1:]
        text = rows[0] if rows else ""
        if r.get("rows", 0) > 1:
            text += f" … ({r['rows']} rows)"
        text = text.replace("|", "\\|")
        return f"`{text[:width]}{'…' if len(text) > width else ''}`" if text else ""
    return ""


def verdict(runs: list[dict]) -> str:
    checks = {r.get("check") for r in runs}
    if "fail" in checks:
        return "**FAIL**"
    if len({r["sha256"] for r in ok(runs) if "sha256" in r}) > 1:
        return "runs differ"
    return "pass" if "pass" in checks else ""


def table(head: list[str], rows: list[list[str]], left: tuple[int, ...] = (0,)) -> str:
    if not rows:
        return "*No results.*"
    marks = ["---" if i in left else "---:" for i in range(len(head))]
    lines = [head, marks, *rows]
    return "\n".join("| " + " | ".join(line) + " |" for line in lines)


# --- tables ------------------------------------------------------------------------


def compared(runs: Runs, prefix: str, groups: set[str]) -> str:
    """Steps that earlier rounds ran too, beside their figures."""
    base = json.loads((HERE / "baseline.json").read_text())
    rows = []
    for step, rs in runs.items():
        if not step.startswith(prefix) or rs[0]["group"] not in groups:
            continue
        b = base["steps"].get(step, {})
        was = b.get("wall")
        # One earlier figure is compared with the median; a list, run by run.
        now = [r["wall_s"] for r in ok(rs)]
        pairs = []
        if was is not None and now:
            if isinstance(was, list):
                pairs = list(zip(was, now, strict=False))
            else:
                pairs = [(was, statistics.median(now))]
        change = " / ".join(f"{100 * (n - w) / w:+.0f}%" for w, n in pairs if w)
        first = ok(rs)[0] if ok(rs) else {}
        then = was if isinstance(was, list) else [was]
        rows.append(
            [
                step.removeprefix(prefix),
                " / ".join(secs(v) for v in then),
                base["sources"].get(b.get("source", ""), "").split(" (")[0],
                walls(rs),
                change,
                cores(first) if first else "",
                f"{b['gb']:.2f}" if "gb" in b else "",
                peak(rs, "peak_footprint_bytes"),
                peak(rs, "peak_rss_bytes"),
                answer(rs, 40),
                verdict(rs),
            ]
        )
    head = ["Step", "Earlier s", "From", "Round 10 s", "Change", "Cores busy"]
    head += ["Earlier GB", "GB", "Peak RSS GB", "Answer", "Check"]
    return table(head, rows, (0, 2, 9, 10))


def plain(runs: Runs, keep: Callable[[str, dict], bool]) -> str:
    rows = []
    for step, rs in runs.items():
        if not keep(step, rs[0]):
            continue
        good = ok(rs)
        note = rs[0].get("note", "")
        if rs[-1]["status"] == "error":
            errors = rs[-1].get("error", "").strip().splitlines()
            note = next((e for e in reversed(errors) if "rror" in e), errors[-1] if errors else "")
        rows.append(
            [
                f"`{step}`",
                rs[0]["group"],
                walls(rs),
                secs(good[0]["user_s"] + good[0]["sys_s"]) if good else "",
                cores(good[0]) if good else "",
                peak(rs, "peak_footprint_bytes"),
                peak(rs, "peak_rss_bytes"),
                answer(rs),
                " ".join(x for x in (verdict(rs), note.replace("|", "\\|")[:160]) if x),
            ]
        )
    head = ["Step", "Group", "Wall s", "CPU s", "Cores busy", "GB", "Peak RSS GB", "Answer", "Note"]
    return table(head, rows, (0, 1, 7, 8))


def closeness_error(runs: Runs) -> str:
    rows = []
    for step, rs in runs.items():
        if "closeness_error" not in step and "closeness_top_error" not in step:
            continue
        for r in ok(rs)[:1]:
            keys, vals = (x.split(",") for x in r["answer"][:2])
            got = dict(zip(keys, vals, strict=False))

            def pct(name: str, got: dict = got) -> str:
                return f"{100 * float(got[name]):.2f}%" if got.get(name) else ""

            sample = next((n for n in r["notices"] if "is an estimate from" in n), "")
            m = re.search(r"from ([\d,]+) of ([\d,]+) nodes", sample)
            rows.append(
                [
                    f"`{step}`",
                    m[1] if m else "",
                    secs(r["wall_s"]),
                    *(pct(k) for k in ("mean", "median", "p99", "worst", "worst_of_top_100")),
                    got.get("top_100_found", ""),
                ]
            )
    head = ["Step", "Nodes sampled", "Wall s", "Mean error", "Median", "99th percentile", "Worst"]
    head += ["Worst of the exact top 100", "Of the exact top 100, in the estimate's"]
    return table(head, rows)


def masks(runs: Runs) -> str:
    rows = []
    for step, rs in runs.items():
        db, _, name = step.partition(".")
        plainname = name.removeprefix("new_")
        if not plainname.startswith("mask_"):
            continue
        own = runs.get(f"{db}.{name.replace('mask_', 'own_', 1)}", [])
        a, b = ok(rs), ok(own)
        same = "" if not (a and b) else "same" if a[0]["sha256"] == b[0]["sha256"] else "**DIFFER**"
        rows.append(
            [
                f"`{db}.{plainname.removeprefix('mask_')}`",
                walls(rs),
                peak(rs, "peak_footprint_bytes"),
                walls(own),
                peak(own, "peak_footprint_bytes"),
                same,
            ]
        )
    head = ["Subgraph and call", "Mask: first / second s", "GB", "Own index: first / second s"]
    return table([*head, "GB", "Answers"], rows)


def repeats(runs: Runs) -> str:
    """The `*_twice` steps print the clock before, between and after two calls."""
    rows = []
    for step, rs in runs.items():
        for r in ok(rs)[:1] if step.endswith("_twice") else []:
            seen = re.findall(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d\.\d+", "\n".join(r["answer"]))
            t = [dt.datetime.fromisoformat(x[:26].replace(" ", "T")) for x in seen]
            if len(t) == 3:
                first, second = ((t[i + 1] - t[i]).total_seconds() for i in (0, 1))
                ratio = f"{second / first:.2f}" if first else ""
                rows.append([f"`{step}`", secs(first), secs(second), ratio])
    return table(["Step", "First call s", "Second call s", "Second / first"], rows)


def trouble(runs: Runs) -> str:
    lines = []
    for step, rs in runs.items():
        for r in rs:
            wrong = r.get("check") == "fail"
            if r["status"] == "ok" and not wrong:
                continue
            why = f"wrong answer, expected {r.get('expected')}" if wrong else r["status"]
            if r["status"] == "timeout":
                why = f"did not finish in {r['timeout_s']} s"
            if r.get("expected_slow"):
                why += " (as expected)"
            more = r.get("note") if r["status"] == "skipped" else ""
            if r["status"] == "error":
                more = " ".join(r.get("error", "").split())[-300:]
            lines.append(f"- `{step}` run {r['run']}: {why}{': ' + more if more else ''}")
    return "\n".join(lines) or "Nothing: every step ended ok, with the right answer."


def provenance(results: Path, runs: Runs) -> str:
    meta = json.loads((results / "meta.json").read_text())
    build = results / "build.json"
    built = json.loads(build.read_text())["build_s"] if build.exists() else None
    host = meta["host"]
    ec2 = host.get("ec2") or {}
    every = [r for rs in runs.values() for r in rs]
    spent = sum(r.get("wall_s") or 0 for r in every if not r["step"].startswith("usecase.run/"))
    starts = [r["started"] for r in every if "started" in r]
    counts: dict[str, int] = {}
    for r in every:
        counts[r["status"]] = counts.get(r["status"], 0) + 1
    rows = [
        ["Binary", f"`{meta['ursa_version']}`, commit `{meta['commit'][:9]}`, {meta['rustc']}"],
        [
            "Machine",
            f"{ec2.get('instance_type', 'not EC2')}: {host['cpus']} CPUs, "
            f"{gb(host.get('mem_bytes'))} GB, Linux {meta['kernel']}",
        ],
        ["Build on the instance", f"{built} s" if built is not None else "not recorded"],
        ["Time in the steps", f"{spent / 3600:.2f} h"],
        ["Runs", ", ".join(f"{n} {k}" for k, n in sorted(counts.items()))],
        ["Memory", meta["memory_measure"] + ". Peak RSS is `time -v`'s."],
        ["First and last step", f"{min(starts)} to {max(starts)}"],
    ]
    return table(["", ""], rows, (0, 1))


def tables(results: Path) -> dict[str, str]:
    runs = load(results)
    kept = {"mask", "repeated", "patterns", "string ids", "closeness", "setup", "use case"}

    def group(g: str, db: str = "") -> str:
        return plain(runs, lambda step, r: r["group"] == g and step.startswith(db))

    return {
        "provenance": provenance(results, runs),
        "bsky23-standard": compared(runs, "bsky23.", {"standard", "setup"}),
        "bsky23-earlier": compared(runs, "bsky23.", {"earlier"}),
        "full-standard": compared(runs, "full.", {"standard"}),
        "full-earlier": compared(runs, "full.", {"earlier"}),
        "features-bsky23": plain(
            runs, lambda s, r: s.startswith(("feat.", "small.")) and r["group"] not in kept
        ),
        "features-full": plain(
            runs, lambda s, r: s.startswith("full.new_") and r["group"] not in kept
        ),
        "closeness-error": closeness_error(runs),
        "closeness": group("closeness"),
        "patterns": group("patterns"),
        "mask": masks(runs),
        "repeated": repeats(runs),
        "string-ids": group("string ids"),
        "use-case": group("use case"),
        "setup": plain(runs, lambda s, r: r["group"] == "setup" and not s.startswith("bsky23.")),
        "trouble": trouble(runs),
    }


def fill(report: str, found: dict[str, str]) -> str:
    for name, text in found.items():
        start, end = f"<!-- round10:{name} -->", f"<!-- /round10:{name} -->"
        if start not in report or end not in report:
            print(f"report10.py: the report has no place for {name}", file=sys.stderr)
            continue
        head, _, rest = report.partition(start)
        report = f"{head}{start}\n{text}\n{end}{rest.partition(end)[2]}"
    return report


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("results", type=Path)
    ap.add_argument("--fill", type=Path, metavar="REPORT", help="update this report in place")
    a = ap.parse_args()
    found = tables(a.results)
    if a.fill:
        a.fill.write_text(fill(a.fill.read_text(), found))
    else:
        for name, text in found.items():
            print(f"### {name}\n\n{text}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
