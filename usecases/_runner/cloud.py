"""Run one use case inside the cloud image: the image's entry point.

    cloud.py --usecase karate --size sample [--compare] [run.py options...]

It gets the size's data, runs ``usecases/<slug>/run.py`` and, with
``--compare``, ``compare/compare.py`` after it, uploads what they wrote, and
exits with the first failure's status. ``sample`` is in the image; ``mid`` and
``full`` need ``--data``, a directory or an ``s3://`` prefix, which is copied to
``--work`` first. Options it does not know go to ``run.py``.

``--max-hours`` limits the whole run, download included. A Fargate task has no
time limit of its own and the stack's reaper sees only EC2 instances, so
``bench-cloud.sh run --usecase`` always passes it. At the limit the run is
killed, whatever was written is uploaded, and the exit status is 124; if the
upload hangs too, the process ends five minutes later regardless.

Only the standard library is needed, plus ``boto3`` for ``s3://`` paths.
"""

from __future__ import annotations

import argparse
import os
import shutil
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path

from ursa_runner import s3_parts, upload_results

USECASES = Path(__file__).resolve().parent.parent
SIZES = ("sample", "mid", "full")
TIMED_OUT = 124
UPLOAD_GRACE_S = 300


def download(src: str, dst: Path) -> None:
    """Copy every object under the ``s3://`` prefix ``src`` into ``dst``."""
    import boto3

    bucket, prefix = s3_parts(src)
    prefix += "/"
    s3 = boto3.client("s3")
    n = 0
    for page in s3.get_paginator("list_objects_v2").paginate(Bucket=bucket, Prefix=prefix):
        for obj in page.get("Contents", []):
            name = obj["Key"].removeprefix(prefix)
            if not name or name.endswith("/"):
                continue
            target = dst / name
            target.parent.mkdir(parents=True, exist_ok=True)
            s3.download_file(bucket, obj["Key"], str(target))
            n += 1
    if not n:
        sys.exit(f"cloud.py: nothing under {src}; upload the data first")
    print(f"downloaded {n} files from {src}", flush=True)


def run(cmd: list[str], deadline: float | None) -> int:
    """Run ``cmd``; its exit status, or 124 if ``deadline`` passes first."""
    print("+", " ".join(cmd), flush=True)
    proc = subprocess.Popen(cmd, start_new_session=True)
    try:
        return proc.wait(None if deadline is None else max(0.0, deadline - time.monotonic()))
    except subprocess.TimeoutExpired:
        # Its `ursa` child is in a session of its own (run_ursa); it ends with
        # the container, whose first process this is.
        os.killpg(proc.pid, signal.SIGKILL)
        proc.wait()
        print("cloud.py: time limit reached; stopped", file=sys.stderr, flush=True)
        return TIMED_OUT


def main(argv: list[str] | None = None) -> int:
    slugs = sorted(p.parent.name for p in USECASES.glob("[!_]*/run.py"))
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0], allow_abbrev=False)
    ap.add_argument("--usecase", required=True, choices=slugs)
    ap.add_argument("--size", required=True, choices=SIZES)
    ap.add_argument("--data", help="mid and full: a directory or an s3:// prefix")
    ap.add_argument("--work", type=Path, default=Path("/work/run"))
    ap.add_argument("--results", help="also upload the results under this s3:// prefix")
    ap.add_argument("--compare", action="store_true", help="then run compare/compare.py")
    ap.add_argument("--max-hours", type=float, help="limit on the whole run")
    ap.add_argument("--ursa", default=shutil.which("ursa") or "ursa", help="the ursa binary")
    a, extra = ap.parse_known_args(argv)
    if a.size != "sample" and not a.data:
        ap.error(f"--size {a.size} needs --data")
    if a.max_hours is not None and not a.max_hours > 0:
        ap.error("--max-hours must be positive")
    usecase = USECASES / a.usecase
    compare = usecase / "compare" / "compare.py"
    if a.compare and not compare.exists():
        ap.error(f"{a.usecase} has no compare/compare.py")

    deadline = None
    if a.max_hours is not None:
        deadline = time.monotonic() + a.max_hours * 3600
        # The backstop, for a download or an upload that never returns.
        guard = threading.Timer(a.max_hours * 3600 + UPLOAD_GRACE_S, os._exit, (TIMED_OUT,))
        guard.daemon = True
        guard.start()

    out = a.work / "out"
    shutil.rmtree(out, ignore_errors=True)  # never upload an earlier run's results
    out.mkdir(parents=True)
    data = a.data
    if data and data.startswith("s3://"):
        local = a.work / "data"
        download(data, local)
        data = str(local)
    where = ["--data", data] if data else []

    cmd = [sys.executable, str(usecase / "run.py"), "--size", a.size, *where]
    status = run([*cmd, "--out", str(out), "--ursa", a.ursa, *extra], deadline)
    if a.compare and status != TIMED_OUT:
        cmd = [sys.executable, str(compare), "--data", data or str(usecase / "sample")]
        cmd += ["--out", str(out / "compare"), "--python", sys.executable, "--ursa", a.ursa]
        status = run(cmd, deadline) or status
    if a.results:
        dest = a.results.rstrip("/")
        upload_results(out, dest)
        if (out / "compare").is_dir():
            upload_results(out / "compare", f"{dest}/compare")
    return status


if __name__ == "__main__":
    sys.exit(main())
