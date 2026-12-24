"""What ``bench-cloud.sh --usecase`` needs to know about a use case, read from
``usecases/<slug>/usecase.toml``, its committed reports and ``prices.toml``.

    python3 usecase_cloud.py resolve SLUG SIZE               instance type, max hours
    python3 usecase_cloud.py estimate SLUG SIZE [--type T] [--hours H]
    python3 usecase_cloud.py newest SLUG [SIZE] < LISTING    the newest run's id

It only reads files (and, for ``newest``, a listing on stdin): it never calls
AWS. Standard library only, Python 3.11 or later (``tomllib``).
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
USECASES = HERE.parent.parent / "usecases"
SIZES = ("sample", "mid", "full")
# The time limit when usecase.toml gives none: ec2-up's own default.
DEFAULT_MAX_HOURS = 6.0


def die(msg: str) -> None:
    sys.exit(f"bench-cloud: {msg}")


def load(slug: str, usecases: Path = USECASES) -> dict:
    path = usecases / slug / "usecase.toml"
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]*", slug) or not path.is_file():
        have = sorted(p.parent.name for p in usecases.glob("[!_]*/usecase.toml"))
        die(f"no use case {slug!r}; there are: {', '.join(have)}")
    return tomllib.loads(path.read_text())


def size_table(spec: dict, slug: str, size: str) -> dict:
    """``[sizes.<size>]``, or stop if the use case does not have that size."""
    if size not in SIZES:
        die(f"--size is one of {', '.join(SIZES)}, not {size!r}")
    table = spec.get("sizes", {}).get(size, {})
    what = table.get("what", "")
    if not table.get("data") or what.startswith("None"):
        die(f"{slug} has no {size} size" + (f" ({what})" if what else ""))
    return table


def positive_hours(value: object, where: str) -> float:
    try:
        hours = float(value)  # type: ignore[arg-type]
    except (TypeError, ValueError):
        hours = 0.0
    if not 0 < hours < float("inf"):
        die(f"{where} must be a positive number of hours, not {value!r}")
    return hours


def resolve(table: dict, instance: str = "", hours: str = "") -> tuple[str, float]:
    """The EC2 type ("" if none is given) and the time limit for a size."""
    instance = instance or table.get("instance", "")
    # The stack's AMI and image are arm64: r7g, t4g, c7gn, but not r7i or g5.
    if instance and not re.fullmatch(r"[a-z]+\d+g[a-z]*\.[a-z0-9-]+", instance):
        die(f"{instance!r} is not a Graviton (arm64) type, and the stack's AMI and image are arm64")
    if hours:
        return instance, positive_hours(hours, "--hours")
    return instance, positive_hours(table.get("max_hours", DEFAULT_MAX_HOURS), "max_hours")


# --- a measured time ----------------------------------------------------------


def measured(slug: str, size: str, usecases: Path = USECASES) -> dict | None:
    """The newest committed report of ``run.py`` for this use case and size.

    The size must be in the title (``## <name>: <size>, ursa ...``) and in the
    file name, so a comparison or a run on generated data never counts.
    """
    best = None
    for path in sorted((usecases / slug / "reports").glob(f"*-{size}-*.md")):
        text = path.read_text()
        if path.stem.endswith("-compare"):
            continue
        title = re.match(rf"## .*: {size}, (ursa \S+)", text)
        total = re.search(r"^- Started (\S+); total ([\d.]+) s$", text, re.M)
        host = re.search(r"^- Host: (.*)$", text, re.M)
        if not (title and total and host):
            continue
        rec = {
            "path": f"usecases/{slug}/reports/{path.name}",
            "ursa": title.group(1),
            "started": total.group(1),
            "seconds": float(total.group(2)),
            "host": host.group(1),
        }
        if best is None or rec["started"] > best["started"]:
            best = rec
    return best


# --- the estimate ---------------------------------------------------------------


def money(usd: float) -> str:
    return "under $0.01" if usd < 0.01 else f"about ${usd:.2f}"


def machine_lines(label: str, price: dict | None, hours: float, run: dict | None) -> list[str]:
    if price is None:
        return [f"  {label}: no hourly price in prices.toml, so no cost"]
    rate = price["usd_per_hour"]
    lines = [f"  {label}: ~${rate:.2f} per hour ({price['source']}, {price['date']})"]
    if run:
        lines.append(f"    the measured steps alone: {money(rate * run['seconds'] / 3600)}")
    lines.append(f"    ceiling, if it runs to the {hours:g} h limit: {money(rate * hours)}")
    return lines


def estimate(slug: str, size: str, instance: str = "", hours: str = "") -> str:
    table = size_table(load(slug), slug, size)
    instance, limit = resolve(table, instance, hours)
    prices = tomllib.loads((HERE / "prices.toml").read_text())
    run = measured(slug, size)
    lines = [
        f"Estimate for {slug}, {size}",
        f"  Data: {table['what']}",
        f"  Time limit: {limit:g} h",
    ]
    if run:
        h = run["seconds"] / 3600
        hours_text = "under 0.01 h" if h < 0.01 else f"{h:.2f} h"
        lines += [
            f"  Measured: {run['seconds']:g} s in total ({hours_text}), {run['ursa']}",
            f"    on {run['host']}",
            f"    from {run['path']}",
            "    Another machine takes a different time. Start-up, the image pull and the data",
            "    copy are billed too, and no report has them.",
        ]
    else:
        lines += [
            "  Measured: nothing. No committed report has this use case at this size, so there",
            "    is no basis for an estimate: below are only the hourly price and the ceiling.",
        ]
    lines += machine_lines(f"Fargate, {prices['fargate']['what']}", prices["fargate"], limit, run)
    if instance:
        price = prices["ec2"].get(instance)
        lines += machine_lines(f"EC2 {instance}, on demand", price, limit, run)
    else:
        lines.append(f"  EC2: usecase.toml has no `instance` for {size}; ec2-up needs a TYPE")
    lines.append(f"  Prices are for {prices['region']} and leave out the EC2 volume, S3 and ECR.")
    return "\n".join(lines)


# --- results ------------------------------------------------------------------


def newest(listing: str, slug: str, size: str = "") -> str:
    """The run id under ``results/<slug>/`` written last, from ``aws s3api
    list-objects-v2`` output (JSON). Run ids carry their size."""
    prefix = f"results/{slug}/"
    best = ("", "")
    for obj in (json.loads(listing) if listing.strip() else {}).get("Contents") or []:
        run_id, slash, _ = obj["Key"].removeprefix(prefix).partition("/")
        if slash and (not size or f"-{size}-" in run_id):
            best = max(best, (obj["LastModified"], run_id))
    return best[1]


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("resolve", "estimate"):
        p = sub.add_parser(name)
        p.add_argument("slug")
        p.add_argument("size")
        p.add_argument("--type", default="")
        p.add_argument("--hours", default="")
    p = sub.add_parser("newest")
    p.add_argument("slug")
    p.add_argument("size", nargs="?", default="")
    a = ap.parse_args(argv)
    if a.cmd == "newest":
        print(newest(sys.stdin.read(), a.slug, a.size))
    elif a.cmd == "estimate":
        print(estimate(a.slug, a.size, a.type, a.hours))
    else:
        instance, hours = resolve(size_table(load(a.slug), a.slug, a.size), a.type, a.hours)
        print(f"{instance or '-'} {hours:g}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
