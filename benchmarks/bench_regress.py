#!/usr/bin/env python3
"""Flag kernels the weekly criterion run found slower than last week's (URSA-47).

The `Bench` workflow saves each run's criterion results as the `ci` baseline
and keeps them as an artifact. This script reads two such trees, compares each
benchmark's median, and says which got slower:

    python3 benchmarks/bench_regress.py \
        --current target/criterion --baseline prev/criterion \
        --history prev/history.jsonl --history-out history.jsonl

A benchmark is a regression when its median is more than `--threshold` slower
(default 15%) AND the two runs' 95% confidence intervals for the median do not
overlap. Hosted runners differ from week to week by a few percent, so the
threshold sits above that noise; an injected 20% slowdown is flagged, a clean
week is not.

`--history` is the file of earlier runs (one JSON line per run: the commit and
each benchmark's median in nanoseconds). The run is appended to it and written
to `--history-out`, and each regression's line shows the last few weeks too, so
a slow drift is visible as well as a step. The table goes to `--summary` (the
job summary on GitHub) and to stdout. The exit status is 1 when any benchmark
regressed, 0 otherwise; a benchmark new this week, or gone, is listed but never
fails the run.

Standard library only, so the workflow needs no install step.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
from dataclasses import dataclass
from pathlib import Path

DEFAULT_THRESHOLD = 0.15
# How many earlier medians a regression's line shows.
HISTORY_SHOWN = 6


@dataclass(frozen=True)
class Estimate:
    """A benchmark's median and its 95% confidence interval, in nanoseconds."""

    median: float
    lower: float
    upper: float


def read_run(root: Path, name: str) -> dict[str, Estimate]:
    """Each benchmark's median under `root` (a `target/criterion` tree), from
    the baseline `name` (`ci`, `new`, ...), keyed by its full id."""
    run: dict[str, Estimate] = {}
    for estimates in sorted(root.rglob(f"{name}/estimates.json")):
        bench_dir = estimates.parent.parent
        meta = bench_dir / name / "benchmark.json"
        if not meta.exists():
            meta = bench_dir / "new" / "benchmark.json"
        try:
            full_id = json.loads(meta.read_text())["full_id"]
        except (OSError, KeyError, json.JSONDecodeError):
            full_id = str(bench_dir.relative_to(root))
        median = json.loads(estimates.read_text())["median"]
        interval = median["confidence_interval"]
        run[full_id] = Estimate(
            median=float(median["point_estimate"]),
            lower=float(interval["lower_bound"]),
            upper=float(interval["upper_bound"]),
        )
    return run


@dataclass(frozen=True)
class Change:
    bench: str
    before: Estimate
    after: Estimate

    @property
    def ratio(self) -> float:
        return self.after.median / self.before.median - 1.0

    def regressed(self, threshold: float) -> bool:
        # Slower by more than the threshold, and not within the two runs'
        # noise: the intervals do not overlap.
        return self.ratio > threshold and self.after.lower > self.before.upper


def compare(
    before: dict[str, Estimate], after: dict[str, Estimate]
) -> tuple[list[Change], list[str], list[str]]:
    """The benchmarks in both runs, and those only in the new run or only in
    the old one."""
    changes = [Change(b, before[b], after[b]) for b in sorted(after) if b in before]
    added = sorted(set(after) - set(before))
    gone = sorted(set(before) - set(after))
    return changes, added, gone


def read_history(path: Path | None) -> list[dict]:
    if path is None or not path.exists():
        return []
    return [json.loads(line) for line in path.read_text().splitlines() if line.strip()]


def human(ns: float) -> str:
    for unit, scale in (("s", 1e9), ("ms", 1e6), ("µs", 1e3)):
        if ns >= scale:
            return f"{ns / scale:.3g} {unit}"
    return f"{ns:.3g} ns"


def report(
    changes: list[Change],
    added: list[str],
    gone: list[str],
    threshold: float,
    history: list[dict],
) -> tuple[str, list[Change]]:
    """The Markdown report, and the regressions."""
    regressions = [c for c in changes if c.regressed(threshold)]
    lines = [
        "## Kernel benchmarks against last week's run",
        "",
        f"{len(changes)} benchmarks compared. A regression is a median more than "
        f"{threshold:.0%} slower whose 95% interval does not overlap last week's.",
        "",
    ]
    if regressions:
        lines += [
            f"**{len(regressions)} regressed:**",
            "",
            "| benchmark | last week | this week | change | earlier medians, oldest first |",
            "|---|---:|---:|---:|---|",
        ]
        for c in sorted(regressions, key=lambda c: -c.ratio):
            earlier = [h["medians"][c.bench] for h in history if c.bench in h.get("medians", {})]
            trail = ", ".join(human(x) for x in earlier[-HISTORY_SHOWN:]) or "none kept"
            lines.append(
                f"| `{c.bench}` | {human(c.before.median)} | {human(c.after.median)} "
                f"| {c.ratio:+.1%} | {trail} |"
            )
        lines.append("")
    else:
        lines += ["No regressions.", ""]
    faster = [c for c in changes if c.ratio < -threshold and c.after.upper < c.before.lower]
    if faster:
        lines.append(
            f"Faster by more than {threshold:.0%}: "
            + ", ".join(f"`{c.bench}` ({c.ratio:+.1%})" for c in faster)
        )
        lines.append("")
    if added:
        lines.append("New this week: " + ", ".join(f"`{b}`" for b in added))
        lines.append("")
    if gone:
        lines.append("No longer run: " + ", ".join(f"`{b}`" for b in gone))
        lines.append("")
    return "\n".join(lines), regressions


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--current", type=Path, required=True, help="this run's target/criterion")
    p.add_argument("--current-name", default="ci", help="its baseline name (default: ci)")
    p.add_argument("--baseline", type=Path, help="last run's target/criterion; none: first run")
    p.add_argument("--baseline-name", default="ci", help="its baseline name (default: ci)")
    p.add_argument("--threshold", type=float, default=DEFAULT_THRESHOLD)
    p.add_argument("--history", type=Path, help="earlier runs, one JSON line each")
    p.add_argument("--history-out", type=Path, help="where to write the history with this run")
    p.add_argument("--commit", default=os.environ.get("GITHUB_SHA", ""))
    p.add_argument("--summary", type=Path, help="append the report here (GITHUB_STEP_SUMMARY)")
    args = p.parse_args(argv)

    after = read_run(args.current, args.current_name)
    if not after:
        print(f"no criterion results named {args.current_name!r} under {args.current}")
        return 2
    history = read_history(args.history)
    if args.history_out:
        entry = {"commit": args.commit, "medians": {b: e.median for b, e in after.items()}}
        args.history_out.write_text("".join(json.dumps(h) + "\n" for h in [*history, entry][-104:]))

    before = read_run(args.baseline, args.baseline_name) if args.baseline else {}
    if not before:
        text = "## Kernel benchmarks\n\nNo earlier run to compare with: this run is the baseline.\n"
        regressions: list[Change] = []
    else:
        changes, added, gone = compare(before, after)
        text, regressions = report(changes, added, gone, args.threshold, history)
    print(text)
    if args.summary:
        with args.summary.open("a") as f:
            f.write(text + "\n")
    return 1 if regressions else 0


if __name__ == "__main__":
    sys.exit(main())
