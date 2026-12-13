"""The shared runner for use cases and benchmarks: each step is its own ``ursa``
process, measured, and its answer checked.

Factored out of ``benchmarks/bluesky_cloud/run.py`` (URSA-109), which uses it
too. What it measures, per step:

- wall, user and sys time of the step's own ``ursa`` process (reaped with
  ``wait4``, so the CPU time is the child's own);
- memory two ways. The main figure is the process's own memory, without the
  pages of a memory-mapped stored index (clean file pages, which the kernel can
  drop and read again): on macOS the lifetime peak ``phys_footprint`` from
  ``proc_pid_rusage``, on Linux the peak of ``RssAnon + RssShmem`` sampled from
  ``/proc/<pid>/status`` while the step runs. Peak RSS (``ru_maxrss`` from
  ``wait4``) is kept beside it; it also counts the mapped index pages a step
  read, so it overstates what an index-reading step uses;
- the ``ursa:`` notices it printed, and its first rows;
- a check: the first row against an expected row (``Step.expect``), or every
  row against an expected table (``Step.expect_rows``), with a relative
  tolerance for floats. A failed check fails the run.

``usecase.py`` (beside this file) drives a use case directory with it. Only the
standard library is needed, plus ``boto3`` for ``s3://`` paths.
"""

from __future__ import annotations

import contextlib
import csv
import ctypes
import ctypes.util
import io
import json
import os
import platform
import shutil
import signal
import subprocess
import sys
import threading
import time
from collections.abc import Callable
from dataclasses import asdict, dataclass, field
from pathlib import Path


@dataclass
class Step:
    name: str
    sql: str
    group: str  # setup | build | algorithm | traversal | pattern | check | query
    graph: str = ""
    # A check of the first row: the expected values, as strings.
    expect: list[str] | None = None
    # A check of the whole answer: the header, then every row, as strings, in
    # order (a use case's ``expected/NN-name.csv``).
    expect_rows: list[list[str]] | None = None
    # Compare floats in `expect` or `expect_rows` to this relative tolerance.
    rel_tol: float = 0.0


@dataclass
class Result:
    name: str
    group: str
    graph: str
    status: str  # ok | error | timeout | skipped
    wall_s: float = 0.0
    user_s: float = 0.0
    sys_s: float = 0.0
    # The process's own peak memory (see ``Footprint``); None if not measured.
    peak_footprint_bytes: int | None = None
    peak_rss_bytes: int = 0
    rows: list[list[str]] = field(default_factory=list)
    columns: list[str] = field(default_factory=list)
    notices: list[str] = field(default_factory=list)
    error: str = ""
    check: str = ""  # pass | fail | "" (not a check, or nothing to compare)
    expected: list[str] | None = None
    # Every row of the answer, for checks and ``--update-expected``.
    # ``as_dict`` leaves it out of ``results.json``.
    all_rows: list[list[str]] = field(default_factory=list, repr=False, compare=False)


def as_dict(r: Result) -> dict:
    """``r`` for ``results.json``: every field but ``all_rows``."""
    d = asdict(r)
    d.pop("all_rows")
    return d


# --- memory -----------------------------------------------------------------
#
# ``ru_maxrss`` counts every resident page, including the clean file-backed
# pages of the memory-mapped stored index (since #382), so a step that reads
# the whole index looks bigger than it is (#533). The footprint leaves those
# pages out.

# How often the footprint is sampled while a step runs, in seconds.
SAMPLE_S = 0.02
_RUSAGE_INFO_V4 = 4


class _RusageInfoV4(ctypes.Structure):
    """``struct rusage_info_v4`` from macOS ``<sys/resource.h>``.

    Every field is a ``uint64_t`` after the 16-byte UUID, so
    ``ri_lifetime_max_phys_footprint`` is at byte 240. The tail is padded well
    past the struct's real size, so the kernel never writes past the buffer.
    """

    _fields_ = [
        ("ri_uuid", ctypes.c_uint8 * 16),
        *(
            (name, ctypes.c_uint64)
            for name in (
                "ri_user_time",
                "ri_system_time",
                "ri_pkg_idle_wkups",
                "ri_interrupt_wkups",
                "ri_pageins",
                "ri_wired_size",
                "ri_resident_size",
                "ri_phys_footprint",
                "ri_proc_start_abstime",
                "ri_proc_exit_abstime",
                "ri_child_user_time",
                "ri_child_system_time",
                "ri_child_pkg_idle_wkups",
                "ri_child_interrupt_wkups",
                "ri_child_pageins",
                "ri_child_elapsed_abstime",
                "ri_diskio_bytesread",
                "ri_diskio_byteswritten",
                "ri_cpu_time_qos_default",
                "ri_cpu_time_qos_maintenance",
                "ri_cpu_time_qos_background",
                "ri_cpu_time_qos_utility",
                "ri_cpu_time_qos_legacy",
                "ri_cpu_time_qos_user_initiated",
                "ri_cpu_time_qos_user_interactive",
                "ri_billed_system_time",
                "ri_serviced_system_time",
                "ri_logical_writes",
                "ri_lifetime_max_phys_footprint",
                "ri_instructions",
                "ri_cycles",
                "ri_billed_energy",
                "ri_serviced_energy",
                "ri_interval_max_phys_footprint",
                "ri_runnable_time",
            )
        ),
        ("ri_reserved", ctypes.c_uint64 * 64),
    ]


assert _RusageInfoV4.ri_lifetime_max_phys_footprint.offset == 240

_proc_pid_rusage = None  # loaded on first use, macOS only; False if unavailable


def _macos_footprint(pid: int) -> int | None:
    """The lifetime peak ``phys_footprint`` of ``pid`` (alive, or exited and not
    yet reaped), or None if it can't be read."""
    global _proc_pid_rusage
    if _proc_pid_rusage is None:
        _proc_pid_rusage = False
        for lib in ("/usr/lib/libproc.dylib", ctypes.util.find_library("System"), None):
            try:
                fn = ctypes.CDLL(lib, use_errno=True).proc_pid_rusage
            except (OSError, AttributeError):
                continue
            fn.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_void_p]
            fn.restype = ctypes.c_int
            _proc_pid_rusage = fn
            break
    if not _proc_pid_rusage:
        return None
    info = _RusageInfoV4()
    try:
        if _proc_pid_rusage(pid, _RUSAGE_INFO_V4, ctypes.byref(info)) != 0:
            return None
    except (OSError, ctypes.ArgumentError):
        return None
    return info.ri_lifetime_max_phys_footprint or None


def _linux_footprint(pid: int) -> int | None:
    """``RssAnon + RssShmem`` of ``pid`` now, in bytes: its resident memory
    without file pages. (``VmHWM`` would count file pages.)"""
    total, seen = 0, False
    try:
        with open(f"/proc/{pid}/status") as fh:
            for line in fh:
                if line.startswith(("RssAnon:", "RssShmem:")):
                    total += int(line.split()[1]) * 1024  # kB
                    seen = True
    except (OSError, ValueError, IndexError):
        return None
    return total if seen else None  # an exited process has no Rss lines


class Footprint:
    """The peak footprint of one child process, from repeated ``sample()`` calls.

    macOS keeps the lifetime peak itself, so a sample after the step's work
    (the last one is taken after exit, before reaping) gives it exactly. Linux
    has no such counter for anonymous memory, so the peak is the largest sample
    and can miss a spike shorter than ``SAMPLE_S``.
    """

    def __init__(self, pid: int) -> None:
        self.pid = pid
        self.peak: int | None = None
        if sys.platform == "darwin":
            self._read = _macos_footprint
        elif sys.platform.startswith("linux"):
            self._read = _linux_footprint
        else:
            self._read = lambda _pid: None

    def sample(self) -> None:
        try:
            v = self._read(self.pid)
        except Exception:  # a measurement never ends the run
            v = None
        if v is not None and (self.peak is None or v > self.peak):
            self.peak = v


def memory_measure() -> str:
    """What ``peak_footprint_bytes`` means on this host, for ``results.json``."""
    if sys.platform == "darwin":
        return "phys_footprint: proc_pid_rusage RUSAGE_INFO_V4 ri_lifetime_max_phys_footprint"
    if sys.platform.startswith("linux"):
        return f"peak RssAnon+RssShmem from /proc/<pid>/status, sampled every {SAMPLE_S}s"
    return "not measured on this platform"


def _wait_done(pid: int, fp: Footprint):
    """``os.wait4``'s result if the child has exited, else None.

    Where ``waitid(WNOWAIT)`` is available, an exited child is sampled once more
    before ``wait4`` reaps it (macOS answers ``proc_pid_rusage`` for a zombie).
    """
    if hasattr(os, "waitid") and hasattr(os, "WNOWAIT"):
        try:
            done = os.waitid(os.P_PID, pid, os.WEXITED | os.WNOHANG | os.WNOWAIT)
        except OSError:
            done = True  # let wait4 below say what happened
        if done is None:
            return None
        fp.sample()
        return os.wait4(pid, 0)
    res = os.wait4(pid, os.WNOHANG)
    return res if res[0] else None


def run_ursa(ursa: str, db: Path, sql: str, timeout: float) -> tuple[Result, str]:
    """Run one ``ursa`` process; return its measurements and its stdout.

    The child is reaped here with ``os.wait4``, so its rusage (CPU time and
    peak RSS) is its own, not the running maximum ``RUSAGE_CHILDREN`` keeps.
    Its footprint is sampled while it runs (see ``Footprint``).
    """
    # `--command=SQL`, not `-c SQL`: SQL that starts with a `--` comment would
    # otherwise be read as an option.
    cmd = [ursa, str(db), "--format", "csv", "--no-init", f"--command={sql}"]
    t0 = time.monotonic()
    proc = subprocess.Popen(
        cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True
    )
    chunks: dict[str, list[bytes]] = {"out": [], "err": []}

    def drain(stream, key: str) -> None:
        for block in iter(lambda: stream.read(1 << 16), b""):
            chunks[key].append(block)

    readers = [
        threading.Thread(target=drain, args=(proc.stdout, "out"), daemon=True),
        threading.Thread(target=drain, args=(proc.stderr, "err"), daemon=True),
    ]
    for t in readers:
        t.start()
    status = "ok"
    fp = Footprint(proc.pid)
    while True:
        fp.sample()
        done = _wait_done(proc.pid, fp)
        if done:
            _, wstatus, ru = done
            break
        if time.monotonic() - t0 > timeout:
            fp.sample()
            os.killpg(proc.pid, signal.SIGKILL)
            _, wstatus, ru = os.wait4(proc.pid, 0)
            status = "timeout"
            break
        time.sleep(SAMPLE_S)
    wall = time.monotonic() - t0
    proc.returncode = os.waitstatus_to_exitcode(wstatus)  # keep Popen from waiting again
    for t in readers:
        t.join()
    if status == "ok" and proc.returncode != 0:
        status = "error"
    r = Result(
        name="",
        group="",
        graph="",
        status=status,
        wall_s=round(wall, 3),
        user_s=round(ru.ru_utime, 3),
        sys_s=round(ru.ru_stime, 3),
        peak_footprint_bytes=fp.peak,
        peak_rss_bytes=_maxrss_bytes(ru.ru_maxrss),
    )
    errtext = b"".join(chunks["err"]).decode("utf-8", "replace")
    r.notices = [ln for ln in errtext.splitlines() if ln.startswith("ursa:")]
    if status != "ok":
        r.error = "\n".join(errtext.splitlines()[-15:]) or f"exit status {proc.returncode}"
    return r, b"".join(chunks["out"]).decode("utf-8", "replace")


def measure(ursa: str, db: Path, step: Step, timeout: float) -> Result:
    """Run ``step`` and check its answer. ``Result.rows`` keeps the first five
    rows; ``Result.all_rows`` (not written to ``results.json``) has them all."""
    r, out = run_ursa(ursa, db, step.sql, timeout)
    r.name, r.group, r.graph = step.name, step.group, step.graph
    every: list[list[str]] = []
    if r.status == "ok":
        rows = list(csv.reader(io.StringIO(out)))
        if rows:
            r.columns, r.rows, every = rows[0], rows[1:6], rows[1:]
    r.all_rows = every
    if step.expect is not None and r.status == "ok":
        r.expected = step.expect
        got = r.rows[0] if r.rows else []
        r.check = "pass" if _matches(got, step.expect, step.rel_tol) else "fail"
    if step.expect_rows is not None and r.status == "ok":
        diff = table_diff([r.columns, *every] if r.columns else [], step.expect_rows, step.rel_tol)
        r.check = "fail" if diff else "pass"
        if diff:
            r.expected = step.expect_rows[0] if step.expect_rows else []
            r.error = diff
    return r


def table_diff(got: list[list[str]], want: list[list[str]], rel_tol: float) -> str:
    """Where ``got`` first differs from ``want``, in words; "" if they match."""
    if len(got) != len(want):
        return f"{len(got)} rows; expected {len(want)}"
    for i, (g, w) in enumerate(zip(got, want, strict=True)):
        if not _matches(g, w, rel_tol):
            return f"line {i + 1} of the expected CSV: got {g}; expected {w}"
    return ""


def _maxrss_bytes(v: int) -> int:
    return v if sys.platform == "darwin" else v * 1024  # Linux reports KiB


def _matches(got: list[str], want: list[str], rel_tol: float) -> bool:
    if len(got) != len(want):
        return False
    for g, w in zip(got, want, strict=True):
        if g == w:
            continue
        try:
            gf, wf = float(g), float(w)
        except ValueError:
            return False
        if abs(gf - wf) > rel_tol * max(abs(wf), 1e-300):
            return False
    return True


# --- data in and results out ------------------------------------------------


def s3_parts(url: str) -> tuple[str, str]:
    bucket, _, key = url[len("s3://") :].partition("/")
    return bucket, key.rstrip("/")


def upload_results(out: Path, dest: str) -> None:
    import boto3

    bucket, prefix = s3_parts(dest)
    s3 = boto3.client("s3")
    for f in sorted(out.iterdir()):
        if f.is_file():
            key = f"{prefix}/{f.name}" if prefix else f.name
            s3.upload_file(str(f), bucket, key)
            print(f"uploaded s3://{bucket}/{key}", flush=True)


def host_info() -> dict:
    info = {
        "platform": platform.platform(),
        "machine": platform.machine(),
        "cpus": os.cpu_count(),
        "label": os.environ.get("BENCH_HOST_LABEL", ""),
    }
    try:
        if sys.platform == "darwin":
            info["mem_bytes"] = int(subprocess.check_output(["sysctl", "-n", "hw.memsize"]))
        else:
            with open("/proc/meminfo") as f:
                info["mem_bytes"] = int(f.readline().split()[1]) * 1024
    except (OSError, ValueError, subprocess.CalledProcessError):
        pass
    # The container's memory limit, which /proc/meminfo (the host's) does not
    # show: cgroup v2, then v1 (Fargate's Linux platform 1.4 uses v1).
    for k, p in (
        ("cgroup_mem_max", "/sys/fs/cgroup/memory.max"),
        ("cgroup_mem_max", "/sys/fs/cgroup/memory/memory.limit_in_bytes"),
        ("cgroup_cpu_max", "/sys/fs/cgroup/cpu.max"),
    ):
        if k not in info:
            with contextlib.suppress(OSError):
                info[k] = Path(p).read_text().strip()
    # On ECS, the task's own size and placement, from the task metadata endpoint.
    meta_uri = os.environ.get("ECS_CONTAINER_METADATA_URI_V4")
    if meta_uri:
        import urllib.request

        with contextlib.suppress(OSError, ValueError):
            with urllib.request.urlopen(f"{meta_uri}/task", timeout=2) as resp:
                task = json.load(resp)
            info["ecs"] = {
                "limits": task.get("Limits"),
                "availability_zone": task.get("AvailabilityZone"),
                "launch_type": task.get("LaunchType"),
                "task_arn": task.get("TaskARN"),
            }
            limits = task.get("Limits") or {}
            if limits.get("Memory"):
                info["mem_bytes"] = int(limits["Memory"]) * 1024 * 1024
    # On EC2, the instance type (IMDSv2), so results say what they ran on.
    elif sys.platform == "linux":
        info.update(_ec2_identity())
    return info


def _ec2_identity() -> dict:
    import urllib.request

    base = "http://169.254.169.254/latest"
    with contextlib.suppress(OSError, ValueError):
        req = urllib.request.Request(
            f"{base}/api/token",
            method="PUT",
            headers={"X-aws-ec2-metadata-token-ttl-seconds": "60"},
        )
        with urllib.request.urlopen(req, timeout=1) as resp:
            token = resp.read().decode()
        req = urllib.request.Request(
            f"{base}/dynamic/instance-identity/document",
            headers={"X-aws-ec2-metadata-token": token},
        )
        with urllib.request.urlopen(req, timeout=1) as resp:
            doc = json.load(resp)
        return {
            "ec2": {
                "instance_type": doc.get("instanceType"),
                "availability_zone": doc.get("availabilityZone"),
            }
        }
    return {}


# --- report -----------------------------------------------------------------


def gb(b: int | None) -> str:
    return f"{b / 1e9:.2f}" if b else ""


def host_name(host: dict) -> str:
    ec2 = (host.get("ec2") or {}).get("instance_type")
    return host.get("label") or (f"EC2 {ec2}" if ec2 else host["platform"])


def memory_footnote() -> str:
    if sys.platform == "darwin":
        return "the lifetime peak `phys_footprint` (`proc_pid_rusage`)."
    return (
        "the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` "
        f"every {SAMPLE_S * 1000:.0f} ms."
    )


def step_table(results: list[Result]) -> list[str]:
    """The steps as a Markdown table, then their notices, errors and the
    footnote on memory: the body of every ``summary.md``."""
    lines = [
        "| Step | Status | Wall s | User s | Memory GB* | Peak RSS GB* | Result | Check |",
        "|---|---|---:|---:|---:|---:|---|---|",
    ]
    for r in results:
        res = " ".join(r.rows[0]) if r.rows else ""
        if len(res) > 40:
            res = res[:37] + "..."
        check = {"pass": "pass", "fail": f"**FAIL** (want {' '.join(r.expected or [])})"}.get(
            r.check, ""
        )
        lines.append(
            f"| {r.name} | {r.status} | {r.wall_s:.2f} | {r.user_s:.2f} | "
            f"{gb(r.peak_footprint_bytes)} | {gb(r.peak_rss_bytes)} | {res} | {check} |"
        )
    notices = [(r.name, n) for r in results for n in r.notices]
    if notices:
        lines += ["", "<details><summary>Notices</summary>", "", "```"]
        lines += [f"{name}: {n}" for name, n in notices]
        lines += ["```", "", "</details>"]
    errors = [r for r in results if r.error]
    for r in errors:
        lines += ["", f"### {r.name}: {r.status}", "", "```", r.error, "```"]
    lines += [
        "",
        "\\* Each step's own `ursa` process. **Memory** is the process's own memory, "
        "without the pages of the memory-mapped stored index (clean file pages the kernel "
        "can drop and read again): " + memory_footnote() + " **Peak RSS** is `ru_maxrss` "
        "from `wait4`; it also counts file pages (the binary, and the mapped index pages "
        "a step read), so it overstates what an index-reading step uses. "
        "Empty when not measured.",
    ]
    return lines


# --- running a plan -----------------------------------------------------------


def select(plan: list[Step], steps: str | None, skip: str | None) -> list[Step]:
    """``plan`` cut down by ``--steps`` and ``--skip`` (comma-separated step
    names or groups)."""
    if steps:
        keep = set(steps.split(","))
        plan = [s for s in plan if s.name in keep or s.group in keep]
    if skip:
        drop = set(skip.split(","))
        plan = [s for s in plan if s.name not in drop and s.group not in drop]
    return plan


def fresh_db(db: Path) -> None:
    """Remove ``db`` and its ``.d`` directory, so no index from an earlier run
    is reused."""
    for p in (db, db.parent / (db.name + ".d")):
        if p.is_dir():
            shutil.rmtree(p)
        elif p.exists():
            p.unlink()


def run_plan(
    ursa: str,
    db: Path,
    plan: list[Step],
    timeout: float,
    log: Callable[[str], None] = lambda s: print(s, flush=True),
) -> list[Result]:
    """Run every step of ``plan`` in its own process, in order, printing a line
    for each. A failed ``setup`` step ends the run."""
    results: list[Result] = []
    for s in plan:
        r = measure(ursa, db, s, timeout)
        results.append(r)
        flag = {"pass": " check pass", "fail": " CHECK FAIL"}.get(r.check, "")
        log(
            f"{r.name:22} {r.status:8} {r.wall_s:9.2f}s  {gb(r.peak_footprint_bytes):>6} GB"
            f" (RSS {gb(r.peak_rss_bytes):>6} GB)"
            f"  {' '.join(r.rows[0]) if r.rows else ''}{flag}"
        )
        for n in r.notices:
            log(f"    {n}")
        if r.status != "ok" and s.group == "setup":
            print(r.error, file=sys.stderr)
            break
    return results


def stored_index_bytes(db: Path) -> int:
    idx = db.parent / (db.name + ".d") / "indexes"
    return sum(f.stat().st_size for f in idx.glob("*.idx")) if idx.is_dir() else 0


def write_results(out: Path, meta: dict, results: list[Result], summary: str) -> None:
    out.mkdir(parents=True, exist_ok=True)
    (out / "results.json").write_text(
        json.dumps({"meta": meta, "steps": [as_dict(r) for r in results]}, indent=2) + "\n"
    )
    (out / "summary.md").write_text(summary)
    print(f"wrote {out / 'results.json'} and {out / 'summary.md'}", flush=True)


def failures(results: list[Result]) -> list[str]:
    """The steps that failed or gave a wrong answer."""
    return [r.name for r in results if r.status != "ok" or r.check == "fail"]
