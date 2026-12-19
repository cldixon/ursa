"""Tests for bench_regress.py (URSA-47): an injected 20% slowdown in one kernel
is flagged, and a week of run-to-run noise is not.

    python3 -m unittest benchmarks/test_bench_regress.py
"""

from __future__ import annotations

import json
import random
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import bench_regress

BENCHES = [
    "scale/pagerank/rmat/32M",
    "scale/bfs_out/rmat/32M",
    "kernel/louvain/er/1M",
    "small/closeness/er/10k",
]


def write_run(root: Path, name: str, medians: dict[str, float], spread: float = 0.03) -> None:
    """A criterion tree with the baseline `name`: each median with a 95%
    interval `spread` either side, as criterion lays it out."""
    for bench, median in medians.items():
        d = root / bench.replace("/", "_")
        (d / name).mkdir(parents=True, exist_ok=True)
        interval = {"lower_bound": median * (1 - spread), "upper_bound": median * (1 + spread)}
        (d / name / "estimates.json").write_text(
            json.dumps({"median": {"point_estimate": median, "confidence_interval": interval}})
        )
        (d / name / "benchmark.json").write_text(json.dumps({"full_id": bench}))


class Regressions(unittest.TestCase):
    def run_pair(self, before: dict[str, float], after: dict[str, float]) -> tuple[int, str]:
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            write_run(tmp / "prev", "ci", before)
            write_run(tmp / "cur", "ci", after)
            summary = tmp / "summary.md"
            history_out = tmp / "history.jsonl"
            code = bench_regress.main(
                [
                    "--current",
                    str(tmp / "cur"),
                    "--baseline",
                    str(tmp / "prev"),
                    "--history-out",
                    str(history_out),
                    "--summary",
                    str(summary),
                    "--commit",
                    "abc",
                ]
            )
            self.assertEqual(len(history_out.read_text().splitlines()), 1)
            return code, summary.read_text()

    def test_an_injected_slowdown_is_flagged(self) -> None:
        before = {b: 1e8 * (i + 1) for i, b in enumerate(BENCHES)}
        after = dict(before)
        after["scale/pagerank/rmat/32M"] *= 1.20
        code, text = self.run_pair(before, after)
        self.assertEqual(code, 1)
        self.assertIn("1 regressed", text)
        self.assertIn("`scale/pagerank/rmat/32M`", text)
        self.assertIn("+20.0%", text)

    def test_a_clean_week_is_not(self) -> None:
        rng = random.Random(7)
        before = {b: 1e8 * (i + 1) for i, b in enumerate(BENCHES)}
        for _ in range(50):
            # Hosted-runner noise: each median within 8% of last week's.
            after = {b: m * (1 + rng.uniform(-0.08, 0.08)) for b, m in before.items()}
            code, text = self.run_pair(before, after)
            self.assertEqual(code, 0, text)
            self.assertIn("No regressions.", text)

    def test_a_slowdown_within_noise_is_not(self) -> None:
        # 20% slower on the median, but last week's interval was wide.
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            write_run(tmp / "prev", "ci", {"k": 1e8}, spread=0.25)
            write_run(tmp / "cur", "ci", {"k": 1.2e8}, spread=0.03)
            self.assertEqual(
                bench_regress.main(
                    ["--current", str(tmp / "cur"), "--baseline", str(tmp / "prev")]
                ),
                0,
            )

    def test_the_first_run_has_nothing_to_compare(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            write_run(tmp / "cur", "ci", {"k": 1e8})
            self.assertEqual(bench_regress.main(["--current", str(tmp / "cur")]), 0)

    def test_history_shows_earlier_weeks(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            write_run(tmp / "prev", "ci", {"k": 1e8})
            write_run(tmp / "cur", "ci", {"k": 1.5e8})
            history = tmp / "history.jsonl"
            history.write_text(
                "".join(json.dumps({"commit": c, "medians": {"k": 1e8}}) + "\n" for c in "abc")
            )
            summary = tmp / "summary.md"
            out = tmp / "out.jsonl"
            code = bench_regress.main(
                [
                    "--current",
                    str(tmp / "cur"),
                    "--baseline",
                    str(tmp / "prev"),
                    "--history",
                    str(history),
                    "--history-out",
                    str(out),
                    "--summary",
                    str(summary),
                ]
            )
            self.assertEqual(code, 1)
            self.assertIn("100 ms, 100 ms, 100 ms", summary.read_text())
            self.assertEqual(len(out.read_text().splitlines()), 4)


if __name__ == "__main__":
    unittest.main()
