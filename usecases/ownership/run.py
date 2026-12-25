"""Run this use case: ``python3 usecases/ownership/run.py --size sample``.

Every step is its own ``ursa`` process, measured and checked by the shared
runner (``usecases/_runner/``); ``--help`` lists the options. Three things are
added here:

- A query that needs a source the data was built without is skipped, and the
  reason is printed and written to the summary. ``usecase.toml``'s ``[needs]``
  says which need what; ``sources.json``, from ``prep.py``, says what there is.
- ``--size sample`` runs twice: on the invented sample, then on the cut of real
  GLEIF groups in ``sample/gleif/``, checked against ``expected/gleif/``.
- On ``mid``, the summary has every row of every answer, not only the first, so
  a number in the post can be traced to a committed report.
"""

import argparse
import csv
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "_runner"))

import usecase  # noqa: E402
from ursa_runner import failures, host_info, run_plan, select, write_results  # noqa: E402

CUT = HERE / "sample" / "gleif"
CUT_EXPECTED = HERE / "expected" / "gleif"


def skips(data: Path | str) -> dict[str, str]:
    """The queries this data cannot answer, each with the reason."""
    if usecase.is_url(data) or not (data / "sources.json").exists():
        return {}
    have = json.loads((data / "sources.json").read_text())
    return {
        query: f"needs {' and '.join(missing)}, which this data was built without"
        for query, needs in usecase.load(HERE)["needs"].items()
        if (missing := [n for n in needs if n not in have])
    }


def say(skipped: dict[str, str]) -> None:
    for query, why in skipped.items():
        print(f"{query:22} skipped: {why}", flush=True)


def summary_with(skipped: dict[str, str], answers: bool):
    """The shared summary, then what was skipped and every answer in full."""
    plain = usecase.summary_md

    def summary(meta: dict, results: list) -> str:
        lines = [plain(meta, results)]
        if skipped:
            lines += ["## Skipped", ""]
            lines += [f"- `{q}`: {why}." for q, why in skipped.items()] + [""]
        if answers:
            lines += ["## Answers", ""]
            for r in results:
                if r.group == "query" and r.columns:
                    rows = [r.columns, ["---"] * len(r.columns), *r.all_rows]
                    lines += [f"### {r.name}", ""]
                    lines += [
                        "| " + " | ".join(c.replace("|", "\\|") for c in row) + " |" for row in rows
                    ]
                    lines += [""]
        return "\n".join(lines).rstrip("\n") + "\n"

    return summary


def run_cut(a: argparse.Namespace) -> int:
    """The same queries on the real cut, against its own expected answers."""
    skipped = skips(CUT)
    spec = usecase.load(HERE)
    plan = usecase.plan_for(HERE, "cut", CUT, spec["check"]["rel_tol"])
    skip = ",".join([*skipped, *filter(None, [a.skip])])
    queries = select(plan[1:], a.steps, skip)
    for s in queries:
        want = CUT_EXPECTED / f"{s.name}.csv"
        if want.exists() and not a.update_expected:
            s.expect_rows = usecase.read_csv(want)
    print("\nThe real GLEIF cut, sample/gleif", flush=True)
    say(skipped)
    started, t0 = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), time.monotonic()
    with tempfile.TemporaryDirectory(prefix="ursa-ownership-") as work:
        results = run_plan(a.ursa, Path(work) / "cut.ursa", plan[:1] + queries, a.timeout)
    meta = {
        "usecase": HERE.name,
        "name": spec["name"],
        "size": "sample (real GLEIF cut)",
        "data": "usecases/ownership/sample/gleif",
        "ursa_version": subprocess.check_output([a.ursa, "--version"], text=True).strip(),
        "host": host_info(),
        "total_s": round(time.monotonic() - t0, 3),
        "started": started,
    }
    out = (a.out or HERE / "out" / "sample").resolve() / "gleif"
    write_results(out, meta, results, summary_with(skipped, False)(meta, results))
    if a.update_expected:
        CUT_EXPECTED.mkdir(parents=True, exist_ok=True)
        for r in results:
            if r.group == "query" and r.status == "ok":
                with open(CUT_EXPECTED / f"{r.name}.csv", "w", newline="") as f:
                    csv.writer(f, lineterminator="\n").writerows([r.columns, *r.all_rows])
    if bad := failures(results):
        print(f"run.py: failed or wrong on the real cut: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


def main() -> int:
    # The options this file acts on; the shared runner reads them all again.
    ap = argparse.ArgumentParser(add_help=False, allow_abbrev=False)
    ap.add_argument("--size", default="sample")
    ap.add_argument("--data")
    ap.add_argument("--out", type=Path)
    ap.add_argument("--steps")
    ap.add_argument("--skip")
    ap.add_argument("--timeout", type=float, default=3600)
    ap.add_argument("--ursa", default=usecase.default_ursa())
    ap.add_argument("--update-expected", action="store_true")
    ap.add_argument("--list", action="store_true")
    root = os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")
    ap.add_argument("--cache", type=Path, default=Path(root).expanduser() / HERE.name)
    a, _ = ap.parse_known_args()

    argv = sys.argv[1:]
    if a.list or "-h" in argv or "--help" in argv:
        return usecase.main(HERE, argv)
    skipped = skips(usecase.data_dir(HERE, a.size, a.data, a.cache))
    if skipped:
        say(skipped)
        argv += ["--skip", ",".join([*skipped, *filter(None, [a.skip])])]
    usecase.summary_md = summary_with(skipped, answers=a.size != "sample")
    status = usecase.main(HERE, argv)
    if a.size == "sample" and not a.data:
        status = run_cut(a) or status
    return status


if __name__ == "__main__":
    sys.exit(main())
