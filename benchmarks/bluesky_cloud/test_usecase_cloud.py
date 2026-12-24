"""Tests for running a use case on the cloud stack (URSA-112): the estimate, the
arguments bench-cloud.sh passes on, and the image's entry point. No AWS and no
Docker: bench-cloud.sh runs with ``--dry-run``, and stand-ins for ``aws`` and
``docker`` that fail the test if anything calls them are first on the PATH.

    python3 -m unittest benchmarks/bluesky_cloud/test_usecase_cloud.py
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
RUNNER = HERE.parent.parent / "usecases" / "_runner"
sys.path[:0] = [str(HERE), str(RUNNER)]
import cloud  # noqa: E402
import usecase_cloud  # noqa: E402

REPORT = """## Toy: mid, ursa 0.17.0 (abc)

- Data: `x`
- Host: big, 16 CPUs, 128 GB
- Started {started}; total {total} s
"""


class Estimate(unittest.TestCase):
    def test_karate_uses_its_report_and_the_recorded_prices(self):
        text = usecase_cloud.estimate("karate", "sample")
        self.assertIn("Measured: 0.1 s in total", text)
        self.assertIn(
            "usecases/karate/reports/2026-12-13-cloud-4cpu-16gb-sample-0.16.0-dev.md", text
        )
        self.assertIn("EC2 r7g.4xlarge, on demand: ~$0.86 per hour", text)
        self.assertIn("ceiling, if it runs to the 1 h limit: about $0.95", text)

    def test_no_report_means_no_estimate(self):
        text = usecase_cloud.estimate("common-crawl", "full", instance="r7g.4xlarge", hours="2")
        self.assertIn("no basis for an estimate", text)
        self.assertNotIn("measured steps", text)
        self.assertIn("ceiling, if it runs to the 2 h limit: about $1.72", text)

    def test_an_unpriced_type_gets_no_cost(self):
        text = usecase_cloud.estimate("karate", "sample", instance="r7g.8xlarge")
        self.assertIn("EC2 r7g.8xlarge, on demand: no hourly price", text)

    def test_missing_sizes_and_bad_values_stop(self):
        for args in (("karate", "mid"), ("karate", "huge"), ("nope", "sample"), ("../x", "sample")):
            with self.subTest(args), self.assertRaises(SystemExit):
                usecase_cloud.estimate(*args)
        for kw in ({"instance": "r7i.4xlarge"}, {"hours": "0"}, {"hours": "nan"}, {"hours": "x"}):
            with self.subTest(kw), self.assertRaises(SystemExit):
                usecase_cloud.estimate("karate", "sample", **kw)

    def test_only_a_run_report_of_that_size_counts(self):
        with tempfile.TemporaryDirectory() as tmp:
            reports = Path(tmp) / "toy" / "reports"
            reports.mkdir(parents=True)
            old = REPORT.format(started="2026-01-01T00:00:00Z", total="10.0")
            new = REPORT.format(started="2026-02-01T00:00:00Z", total="20.0")
            (reports / "2026-01-01-big-mid-0.17.0.md").write_text(old)
            (reports / "2026-02-01-big-generated-mid-0.17.0.md").write_text(
                new.replace("Toy: mid", "Toy: a generated network")
            )
            (reports / "2026-02-01-big-mid-0.17.0-compare.md").write_text(new)
            got = usecase_cloud.measured("toy", "mid", Path(tmp))
            self.assertEqual(got["seconds"], 10.0)
            self.assertIsNone(usecase_cloud.measured("toy", "full", Path(tmp)))

    def test_newest_run_is_by_time_not_name(self):
        def obj(run_id, when):
            return {"Key": f"results/toy/{run_id}/summary.md", "LastModified": when}

        listing = json.dumps(
            {
                "Contents": [
                    obj("gh-1-1-mid-ursa-0.17.0", "2026-01-01T00:00:00Z"),
                    obj("20260301T000000Z-sample-ursa-0.17.0", "2026-03-01T00:00:00Z"),
                    obj("20260201T000000Z-mid-ursa-0.17.0", "2026-02-01T00:00:00Z"),
                ]
            }
        )
        self.assertIn("20260301", usecase_cloud.newest(listing, "toy"))
        self.assertIn("20260201", usecase_cloud.newest(listing, "toy", "mid"))
        self.assertEqual(usecase_cloud.newest("", "toy"), "")


class DryRun(unittest.TestCase):
    def bench(self, *args, version="0.16.0", **env):
        with tempfile.TemporaryDirectory() as tmp:
            called = Path(tmp) / "called"
            for tool in ("aws", "docker"):
                stub = Path(tmp) / tool
                stub.write_text(f'#!/bin/sh\necho "{tool} $*" >> "{called}"\nexit 1\n')
                stub.chmod(0o755)
            path = f"{tmp}{os.pathsep}{os.environ['PATH']}"
            base = {"PATH": path, "HOME": tmp, "TMPDIR": tmp, "URSA_VERSION": version}
            p = subprocess.run(
                [str(HERE / "bench-cloud.sh"), *args],
                capture_output=True,
                text=True,
                env={**base, **env},
            )
            self.assertFalse(called.exists(), "a real aws or docker command ran")
        return p

    def command(self, p):
        """The container command in the logged `ecs run-task`."""
        line = next(ln for ln in p.stderr.splitlines() if " ecs run-task " in ln)
        overrides = re.search(r"--overrides (.*) --query", line).group(1).replace("\\", "")
        return json.loads(overrides)["containerOverrides"][0]["command"]

    def test_run_keeps_the_limit_last(self):
        p = self.bench(
            "run", "--usecase", "karate", "--size", "sample", "--compare",
            "--max-hours", "99", "--dry-run", BENCH_RUN_ID="r1",
        )  # fmt: skip
        self.assertEqual(p.returncode, 0, p.stderr)
        cmd = self.command(p)
        self.assertEqual(cmd[-2:], ["--max-hours", "1"])
        self.assertIn("s3://dry-run-bucket/results/karate/r1", cmd)
        self.assertNotIn("--data", cmd)
        self.assertIn("ursa-bluesky-bench:usecases-0.16.0", p.stderr)
        self.assertLess(p.stderr.index("Estimate for karate"), p.stderr.index("run-task"))

    def test_run_reads_other_sizes_from_the_bucket(self):
        p = self.bench("--dry-run", "run", "--usecase", "crates", "--size", "mid", "--hours", "2")
        cmd = self.command(p)
        self.assertIn("s3://dry-run-bucket/usecases/crates/mid", cmd)
        self.assertEqual(cmd[-1], "2")

    def test_ec2_up_starts_the_type_with_the_limit(self):
        p = self.bench("ec2-up", "--usecase", "karate", "--size", "sample", "--dry-run")
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIn("--instance-type r7g.4xlarge", p.stderr)
        self.assertIn("ursa-bench-expires", p.stderr)
        self.assertIn("--instance-initiated-shutdown-behavior terminate", p.stderr)
        self.assertRegex(p.stderr, r"\| expires=20\d\d-")
        self.assertNotRegex(p.stderr, r"\| .*@[A-Z_]+@")
        self.assertNotIn("dry-run-bucket/data/", p.stderr)

    def test_refusals_start_nothing(self):
        uc = ("--usecase", "karate", "--size", "sample")
        for args, version in (
            (("run", *uc), ""),
            (("run", *uc, "--hours", "13"), "0.16.0"),
            (("ec2-up", *uc, "--hours", "13"), "0.16.0"),
            (("run", "--usecase", "karate"), "0.16.0"),
            (("ec2-up", "--usecase", "common-crawl", "--size", "full"), "0.16.0"),
            (("upload-data", *uc, "/tmp"), "0.16.0"),
        ):
            with self.subTest(args):
                p = self.bench("--dry-run", *args, version=version)
                self.assertNotEqual(p.returncode, 0)
                self.assertNotRegex(p.stderr, r"run-task|run-instances|s3 cp")

    def test_dry_run_is_not_taken_from_an_ec2_exec_command(self):
        p = self.bench("--dry-run", "ec2-exec", "tool", "--dry-run")
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIn("tool", p.stderr)
        self.assertRegex(p.stderr, r"tool\\? --dry-run")

    def test_every_command_has_a_dry_run(self):
        with tempfile.TemporaryDirectory() as data:
            for name in ("deidentified_follows_edgelist.parquet", "deidentified_nodes.csv.gz"):
                (Path(data) / name).touch()
            for args in (
                ("deploy",), ("outputs",), ("push",), ("push", "--usecases"), ("run",),
                ("upload-data", data), ("results", "x"), ("ec2-up",), ("ec2-status",),
                ("ec2-exec", "ls"), ("ec2-connect",), ("ec2-down",),
                ("fetch-results", "--usecase", "karate"),
                ("upload-data", "--usecase", "crates", "--size", "mid", data),
            ):  # fmt: skip
                with self.subTest(args):
                    p = self.bench("--dry-run", *args)
                    self.assertEqual(p.returncode, 0, p.stderr)


class Entrypoint(unittest.TestCase):
    def test_a_run_past_the_limit_is_stopped(self):
        cmd = [sys.executable, "-c", "import time; time.sleep(60)"]
        t0 = time.monotonic()
        self.assertEqual(cloud.run(cmd, t0 + 0.5), cloud.TIMED_OUT)
        self.assertLess(time.monotonic() - t0, 10)
        self.assertEqual(cloud.run([sys.executable, "-c", "raise SystemExit(3)"], None), 3)


if __name__ == "__main__":
    unittest.main()
