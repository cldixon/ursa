"""Draw the route network on a world map, as an SVG, for the post and the README.

Every airport pair with a nonstop route is a straight line between the two
airports in an equirectangular projection (longitude across, latitude up), so
long routes are drawn as chords, not great circles. Airports are dots sized by
their number of routes. The data comes from ``ursa`` reading the sample.

Usage::

    python3 usecases/airlines/map.py [--data DIR] [--out route-map.svg]

Standard library only, plus the ``ursa`` binary.
"""

from __future__ import annotations

import argparse
import csv
import io
import math
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
W, H = 1000, 500


def xy(lon: float, lat: float) -> tuple[float, float]:
    return (lon + 180) / 360 * W, (90 - lat) / 180 * H


def query(ursa: str, sql: str) -> list[list[str]]:
    out = subprocess.run(
        [ursa, "--no-init", "--format", "csv", f"--command={sql}"],
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    return list(csv.reader(io.StringIO(out)))[1:]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--data", type=Path, default=HERE / "sample")
    ap.add_argument("--out", type=Path, default=HERE / "route-map.svg")
    built = HERE.parent.parent / "target" / "release" / "ursa"
    ap.add_argument(
        "--ursa", default=shutil.which("ursa") or (str(built) if built.exists() else "ursa")
    )
    a = ap.parse_args()
    d = a.data.resolve().as_posix()
    pairs = query(
        a.ursa,
        f"""SELECT s.lon, s.lat, t.lon, t.lat
FROM (SELECT DISTINCT least(src, dst) AS a, greatest(src, dst) AS b
      FROM '{d}/edges.parquet') r
JOIN '{d}/nodes.parquet' s ON s.id = r.a
JOIN '{d}/nodes.parquet' t ON t.id = r.b
ORDER BY r.a, r.b""",
    )
    dots = query(
        a.ursa,
        f"""SELECT n.lon, n.lat, count(*) AS routes
FROM '{d}/nodes.parquet' n JOIN '{d}/edges.parquet' e ON n.id IN (e.src, e.dst)
GROUP BY n.id, n.lon, n.lat ORDER BY routes, n.id""",
    )
    segs = []
    for lon1, lat1, lon2, lat2 in pairs:
        w, e = float(lon1), float(lon2)
        x1, y1 = xy(w, float(lat1))
        x2, y2 = xy(e, float(lat2))
        if abs(e - w) <= 180:
            segs.append(f"M{x1:.1f} {y1:.1f}L{x2:.1f} {y2:.1f}")
            continue
        # Across the date line: draw it the short way, from each end off the
        # edge of the map (the viewBox clips what lies outside).
        shift = W if e < w else -W
        segs.append(f"M{x1:.1f} {y1:.1f}L{x2 + shift:.1f} {y2:.1f}")
        segs.append(f"M{x1 - shift:.1f} {y1:.1f}L{x2:.1f} {y2:.1f}")
    circles = []
    for lon, lat, routes in dots:
        x, y = xy(float(lon), float(lat))
        r = 0.6 + math.sqrt(int(routes)) / 6
        circles.append(f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{r:.1f}"/>')
    svg = "\n".join(
        [
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" '
            f'width="{W}" height="{H}" role="img" aria-label="The world airline route '
            f'network: {len(pairs):,} airport pairs between {len(dots):,} airports">',
            f'<rect width="{W}" height="{H}" fill="#0b1220"/>',
            '<path fill="none" stroke="#5eead4" stroke-opacity="0.08" stroke-width="0.5" d="'
            + "".join(segs)
            + '"/>',
            '<g fill="#fbbf24" fill-opacity="0.7">',
            *circles,
            "</g>",
            f'<text x="8" y="{H - 8}" fill="#94a3b8" font-family="sans-serif" '
            'font-size="10">OpenFlights routes (2014), ODbL. Drawn by usecases/airlines/map.py'
            "</text>",
            "</svg>",
            "",
        ]
    )
    a.out.write_text(svg)
    print(f"wrote {a.out} ({a.out.stat().st_size:,} bytes): {len(pairs):,} pairs")
    return 0


if __name__ == "__main__":
    sys.exit(main())
