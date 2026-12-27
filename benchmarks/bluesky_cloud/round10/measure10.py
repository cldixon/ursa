"""Run and measure the steps of benchmark round 10 (``steps10.py``).

``round10.sh`` starts it on the instance, after it has built ``ursa``. Each step is
one ``ursa`` process under ``/usr/bin/time -v``. A step's result is one line of
``results.jsonl`` a run, written as soon as the run ends:

- ``wall_s``, ``user_s``, ``sys_s``; ``peak_rss_bytes`` (``time -v``'s maximum
  resident set) and ``peak_footprint_bytes``, the shared runner's figure, which
  leaves out the pages of the memory-mapped index (what the earlier rounds call
  memory);
- ``rows`` (the lines of the answer), ``answer`` (the first ones), and
  ``sha256`` of the whole answer;
- ``status``: ``ok``, ``error``, ``timeout`` or ``skipped`` (with a ``note``), and
  ``check`` where the answer is known.

What each run printed is in ``raw/`` beside it: ``.sql``, ``.out``, ``.err``,
``.time``.

Restarting: a run that has a line is not run again, whatever became of it; only
``skipped`` ones are tried again. ``--retry`` tries again those that failed or
timed out too. A step that fails or times out never stops the ones after it,
except those that need it, which are skipped.

    python3.11 measure10.py --repo CHECKOUT --ursa BIN --raw DATA --work /work/r10
    python3.11 measure10.py ... --dry-run          # every step and its SQL; runs nothing
    python3.11 measure10.py ... --only 'string.*'  # some steps

Standard library only, and the ``aws`` command for ``--dest``. Python 3.11.
"""

from __future__ import annotations

import argparse
import contextlib
import csv
import fnmatch
import hashlib
import io
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import steps10  # noqa: E402

TIME = "/usr/bin/time"
# Steps that are not run.py's say what the engine did, and keep every index they
# store: the default limit (a quarter of the free disk) would evict some.
PRELUDE = "SET ursa.notices = 'all'; SET ursa.index_storage_limit = '120GiB'; "
SYNC_EVERY_S = 300  # results go to S3 between steps, at most this often
KEEP_FREE = 10 << 30  # do not start a step with less disk than this


def utc(t: float | None = None) -> str:
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(t))


def log(text: str) -> None:
    print(f"{utc()} {text}", flush=True)


# --- processes --------------------------------------------------------------------


def children(pid: int) -> list[int]:
    """The processes whose parent is ``pid``."""
    out = []
    for p in Path("/proc").glob("[0-9]*/stat"):
        with contextlib.suppress(OSError, ValueError, IndexError):
            # "pid (name) state ppid ...": the name can hold spaces and brackets.
            if int(p.read_text().rpartition(")")[2].split()[1]) == pid:
                out.append(int(p.parent.name))
    return out


def descendants(pid: int) -> list[int]:
    out = []
    for c in children(pid):
        out += [c, *descendants(c)]
    return out


def kill(pids: list[int]) -> None:
    for p in pids:
        with contextlib.suppress(OSError):
            os.kill(p, signal.SIGKILL)


def expendable() -> None:
    """If memory runs out, the kernel should end the step, not this driver or
    the SSM agent."""
    with contextlib.suppress(OSError):
        Path("/proc/self/oom_score_adj").write_text("1000")


def time_report(path: Path) -> dict:
    """What GNU time -v wrote."""
    want = {
        "User time (seconds)": ("user_s", float),
        "System time (seconds)": ("sys_s", float),
        "Maximum resident set size (kbytes)": ("peak_rss_bytes", lambda v: int(v) * 1024),
        "Major (requiring I/O) page faults": ("major_faults", int),
        "Minor (reclaiming a frame) page faults": ("minor_faults", int),
        "Voluntary context switches": ("voluntary_switches", int),
        "Involuntary context switches": ("involuntary_switches", int),
        "File system inputs": ("fs_read_bytes", lambda v: int(v) * 512),
        "File system outputs": ("fs_write_bytes", lambda v: int(v) * 512),
    }
    out: dict = {}
    with contextlib.suppress(OSError):
        for line in path.read_text().splitlines():
            key, _, value = line.strip().rpartition(": ")
            if key in want:
                name, parse = want[key]
                with contextlib.suppress(ValueError):
                    out[name] = parse(value)
    return out


def run(cmd: list[str], stem: Path, timeout: float, runner, footprint: bool) -> dict:
    """Run ``cmd``, its output to ``stem``.out and .err, and measure it."""
    timed = os.access(TIME, os.X_OK)
    report = stem.with_name(stem.name + ".time")
    report.unlink(missing_ok=True)
    wrapped = [TIME, "-v", "-o", str(report), *cmd] if timed else cmd
    out, err = stem.with_name(stem.name + ".out"), stem.with_name(stem.name + ".err")
    timed_out = False
    with open(out, "wb") as fo, open(err, "wb") as fe:
        t0 = time.monotonic()
        proc = subprocess.Popen(
            wrapped,
            stdin=subprocess.DEVNULL,
            stdout=fo,
            stderr=fe,
            start_new_session=True,
            preexec_fn=expendable,
        )
        fp = None if timed else runner.Footprint(proc.pid)
        while True:
            if fp is None and (kids := children(proc.pid)):
                fp = runner.Footprint(kids[0])
            if fp:
                fp.sample()
            pid, wstatus, ru = os.wait4(proc.pid, os.WNOHANG)
            if pid:
                break
            if not timed_out and time.monotonic() - t0 > timeout:
                timed_out = True
                # The command and all it started; `time` lives to write its report.
                kill(descendants(proc.pid) if timed else [*descendants(proc.pid), proc.pid])
            time.sleep(runner.SAMPLE_S)
        wall = time.monotonic() - t0
    code = proc.returncode = os.waitstatus_to_exitcode(wstatus)
    rec = {
        "status": "timeout" if timed_out else "ok" if code == 0 else "error",
        "exit": code,
        "wall_s": round(wall, 3),
        "user_s": round(ru.ru_utime, 3),
        "sys_s": round(ru.ru_stime, 3),
        "peak_rss_bytes": ru.ru_maxrss * 1024,
        "peak_footprint_bytes": fp.peak if fp and footprint else None,
    }
    rec.update(time_report(report))
    errors = err.read_text(errors="replace")
    if rec["status"] == "error":
        rec["error"] = "\n".join(errors.splitlines()[-15:])
        # GNU time gives 128 + the signal; a plain child, minus the signal.
        if code in (137, -9):
            rec["error"] = f"killed by the kernel, most likely out of memory\n{rec['error']}"
    rec["notices"] = [ln for ln in errors.splitlines() if ln.startswith("ursa:")]
    return rec


# --- the run ------------------------------------------------------------------------


class Round:
    def __init__(self, a: argparse.Namespace) -> None:
        self.a = a
        bench = a.repo / "benchmarks" / "bluesky_cloud"
        sys.path[:0] = [str(bench), str(a.repo / "usecases" / "_runner")]
        import run as run_py
        import ursa_runner

        self.run_py, self.runner = run_py, ursa_runner
        self.plan = steps10.plan(run_py, a.repo, a.work, a.raw, a.ursa)
        self.out = a.work / "out"
        self.lines = self.out / "results.jsonl"
        self.last: dict[tuple[str, int], dict] = {}
        self.synced = time.monotonic()
        self.functions: set[str] | None = None

    # results

    def load(self) -> None:
        if self.lines.exists():
            for line in self.lines.read_text().splitlines():
                with contextlib.suppress(ValueError):  # a line cut short by a crash
                    r = json.loads(line)
                    self.last[r["step"], r["run"]] = r

    def write(self, rec: dict) -> None:
        self.last[rec["step"], rec["run"]] = rec
        with open(self.lines, "a") as f:
            f.write(json.dumps(rec) + "\n")
            f.flush()
            os.fsync(f.fileno())

    def sync(self, force: bool = False) -> None:
        if not self.a.dest or not (force or time.monotonic() - self.synced > SYNC_EVERY_S):
            return
        cmd = ["aws", "s3", "sync", "--only-show-errors", str(self.out), self.a.dest]
        try:
            p = subprocess.run(cmd, capture_output=True, text=True, timeout=300)
            problem = p.stderr.strip()[-300:] if p.returncode else ""
        except (OSError, subprocess.TimeoutExpired) as e:
            problem = type(e).__name__
        if problem:
            log(f"the upload failed; it is tried again later: {problem}")
        self.synced = time.monotonic()

    # guards

    def ask(self, sql: str) -> subprocess.CompletedProcess:
        cmd = [self.a.ursa, "--no-init", "--format", "csv", f"--command={sql}"]
        return subprocess.run(cmd, capture_output=True, text=True, timeout=60)

    def has_function(self, name: str) -> bool:
        if self.functions is None:
            p = self.ask("SELECT DISTINCT name FROM ursa_functions()")
            self.functions = set(p.stdout.split())
        return name in self.functions

    def why_not(self, s: steps10.S, left: float) -> str:
        """Why the step cannot run now; "" if it can."""
        for n in s.needs:
            runs = [r for (step, _), r in self.last.items() if step == n]
            if not any(r["status"] == "ok" for r in runs):
                return f"needs {n}, which has not ended ok"
        if s.fn and not self.has_function(s.fn):
            return f"this build has no {s.fn}()"
        if s.setting and (p := self.ask(s.setting)).returncode:
            return f"this build refuses {s.setting}: {p.stderr.strip()[-200:]}"
        if left < 60:
            return "no time left before the instance's end"
        if shutil.disk_usage(self.a.work).free < self.a.keep_free:
            return "too little disk left"
        return ""

    # running

    def one(self, s: steps10.S, n: int, left: float) -> dict:
        db = self.a.work / (s.db or s.name.split(".")[0])
        db.mkdir(parents=True, exist_ok=True)
        stem = self.out / "raw" / f"{s.name}.{n}"
        timeout = min(s.timeout * self.a.scale, left)
        rec: dict = {"step": s.name, "run": n, "group": s.group, "timeout_s": round(timeout)}
        rec["started"] = utc()
        if s.cmd:
            cmd, sql = s.cmd, " ".join(s.cmd)
        else:
            sql = s.sql if s.group in ("setup", "standard") else PRELUDE + s.sql
            cmd = [self.a.ursa, str(db / "bench.ursa"), "--format", "csv", "--no-init"]
            cmd.append(f"--command={sql}")
        stem.with_name(stem.name + ".sql").write_text(sql.strip() + "\n")
        rec.update(run(cmd, stem, timeout, self.runner, footprint=not s.cmd))
        answer = stem.with_name(stem.name + ".out").read_bytes()
        rec["rows"] = max(answer.count(b"\n") - 1, 0)
        rec["sha256"] = hashlib.sha256(answer).hexdigest()[:16]
        head = answer[:4000].decode("utf-8", "replace").splitlines()[:12]
        rec["answer"] = head
        if s.expect and rec["status"] == "ok":
            got = list(csv.reader(io.StringIO("\n".join(head))))
            row = got[1] if len(got) > 1 else []
            ok = self.runner._matches(row, s.expect, s.rel_tol)
            rec["check"] = "pass" if ok else "fail"
            if not ok:
                rec["expected"] = s.expect
        if not s.cmd:
            rec["index_bytes"] = self.runner.stored_index_bytes(db / "bench.ursa")
        rec["disk_free_bytes"] = shutil.disk_usage(self.a.work).free
        if s.note:
            rec["note"] = s.note
        if s.slow:
            rec["expected_slow"] = True
        rec["sql"] = sql.strip()
        return rec

    def usecase_steps(self) -> None:
        """The use case's own results, a line for each of its queries."""
        path = self.a.work / "usecase" / "out" / "results.json"
        if not path.exists():
            return
        shutil.copytree(path.parent, self.out / "usecase", dirs_exist_ok=True)
        for r in json.loads(path.read_text())["steps"]:
            rec = {"step": f"usecase.run/{r['name']}", "run": 1, "group": "use case"}
            rec.update({k: v for k, v in r.items() if k not in ("name", "group", "graph")})
            rec["answer"] = [",".join(r["columns"]), *(",".join(x) for x in r["rows"])]
            rec["rows"] = len(r["rows"])
            for k in ("columns", "expected"):
                rec.pop(k, None)
            self.write(rec)

    def link_data(self) -> None:
        """What run.py's fetch_data does: each work directory's data/ links to the files."""
        for db in ("bsky23", "full"):
            d = self.a.work / db / "data"
            d.mkdir(parents=True, exist_ok=True)
            for name in (self.run_py.FOLLOWS, self.run_py.NODES):
                if not (self.a.raw / name).exists():
                    sys.exit(f"measure10.py: {self.a.raw / name} not found")
                if not (d / name).exists():
                    (d / name).symlink_to((self.a.raw / name).resolve())

    def fresh(self, s: steps10.S) -> None:
        """Before a database's `define` step: no trace of an earlier attempt."""
        if s.name.endswith(".define") and s.db:
            self.runner.fresh_db(self.a.work / s.db / "bench.ursa")

    def write_meta(self) -> None:
        def said(*cmd: str) -> str:
            with contextlib.suppress(OSError, subprocess.CalledProcessError):
                return subprocess.check_output(cmd, text=True, stderr=subprocess.DEVNULL).strip()
            return ""

        meta = {
            "ursa_version": said(self.a.ursa, "--version"),
            "commit": said("git", "-C", str(self.a.repo), "rev-parse", "HEAD"),
            "rustc": said("rustc", "+1.97.0", "--version"),
            "kernel": said("uname", "-r"),
            "host": self.runner.host_info(),
            "memory_measure": self.runner.memory_measure(),
            "time": TIME if os.access(TIME, os.X_OK) else "wait4 (no GNU time)",
            "raw_bytes": {
                n: (self.a.raw / n).stat().st_size for n in (self.run_py.FOLLOWS, self.run_py.NODES)
            },
            "started": utc(),
        }
        (self.out / "meta.json").write_text(json.dumps(meta, indent=2) + "\n")

    def go(self) -> int:
        (self.out / "raw").mkdir(parents=True, exist_ok=True)
        self.link_data()
        self.write_meta()
        self.load()
        again = {"skipped", "error", "timeout"} if self.a.retry else {"skipped"}
        todo = [
            (s, n)
            for s in self.plan
            if fnmatch.fnmatch(s.name, self.a.only)
            for n in range(1, s.repeat + 1)
            if self.last.get((s.name, n), {}).get("status", "skipped") in again
        ]
        log(f"{len(todo)} runs to do, {len(self.last)} lines already there")
        for i, (s, n) in enumerate(todo, 1):
            left = self.a.deadline - time.time() if self.a.deadline else float("inf")
            why = self.why_not(s, left)
            if why:
                rec = {"step": s.name, "run": n, "group": s.group, "status": "skipped"}
                rec |= {"note": why, "started": utc(), "sql": s.sql.strip()}
            else:
                self.fresh(s)
                (self.out / "running").write_text(f"{utc()} {s.name} run {n}\n")
                rec = self.one(s, n, left)
            self.write(rec)
            if s.name == "usecase.run" and rec["status"] != "skipped":
                self.usecase_steps()
            gb = self.runner.gb
            log(
                f"[{i}/{len(todo)}] {s.name}.{n} {rec['status']} {rec.get('wall_s', 0):.2f}s "
                f"{gb(rec.get('peak_footprint_bytes'))} GB {rec.get('check', '')} "
                f"{rec.get('note', '') if why else ' | '.join(rec.get('answer', [])[1:2])[:120]}"
            )
            self.sync()
        (self.out / "running").unlink(missing_ok=True)
        counts: dict[str, int] = {}
        for r in self.last.values():
            counts[r["status"]] = counts.get(r["status"], 0) + 1
        wrong = [r["step"] for r in self.last.values() if r.get("check") == "fail"]
        log(f"done: {counts}; wrong answers: {', '.join(wrong) or 'none'}")
        self.sync(force=True)
        return 0

    def show(self) -> None:
        total = 0.0
        for s in self.plan:
            if not fnmatch.fnmatch(s.name, self.a.only):
                continue
            total += s.timeout * s.repeat
            guards = [f"runs {s.repeat}", f"timeout {s.timeout:g} s"]
            guards += [f"needs {n}" for n in s.needs]
            guards += [f"if {s.fn}() exists"] if s.fn else []
            guards += [f"if the build takes {s.setting}"] if s.setting else []
            guards += ["expected to time out"] if s.slow else []
            sql = " ".join(s.cmd) if s.cmd else re.sub(r"\s+", " ", s.sql).strip()
            print(f"{s.name} [{s.group}] {'; '.join(guards)}\n    {sql}")
        print(f"{len(self.plan)} steps; if every run reached its timeout: {total / 3600:.1f} h")


def scheduled_shutdown() -> float | None:
    """When this instance ends itself (ec2-user-data.sh), if systemd knows."""
    with contextlib.suppress(OSError, ValueError, AttributeError):
        text = Path("/run/systemd/shutdown/scheduled").read_text()
        return int(re.search(r"^USEC=(\d+)", text, re.M)[1]) / 1e6
    return None


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--repo", type=Path, required=True, help="the checkout ursa was built from")
    ap.add_argument("--ursa", required=True, help="the ursa binary")
    ap.add_argument("--raw", type=Path, required=True, help="the directory with the two files")
    ap.add_argument("--work", type=Path, required=True, help="databases, and out/ for results")
    ap.add_argument("--dest", help="s3:// prefix the results go to")
    ap.add_argument("--only", default="*", help="run only the steps this pattern matches")
    ap.add_argument("--retry", action="store_true", help="also what failed or timed out")
    ap.add_argument("--dry-run", action="store_true", help="print the steps, run nothing")
    ap.add_argument("--scale", type=float, default=1.0, help="multiplies every timeout")
    ap.add_argument("--keep-free", type=float, default=KEEP_FREE, help="bytes of disk to leave")
    ap.add_argument(
        "--margin",
        type=float,
        default=15,
        help="stop this many minutes before the instance's scheduled shutdown (default 15)",
    )
    a = ap.parse_args()
    for name in ("repo", "raw", "work"):
        setattr(a, name, getattr(a, name).resolve())
    end = scheduled_shutdown()
    a.deadline = end - a.margin * 60 if end else None
    r = Round(a)
    if a.dry_run:
        r.show()
        return 0
    if a.deadline:
        log(f"no step runs past {utc(a.deadline)}")
    return r.go()


if __name__ == "__main__":
    sys.exit(main())
