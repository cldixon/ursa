"""Draw the web map as an SVG: every domain in the cut where ``layout_fa2``
puts it from its links alone, sized by the links it gets, for the post and the
README. Reads the answer of ``queries/09-web-map.sql``, run by ``ursa``, and
writes it beside the SVG as ``web-map.csv`` (``name``, ``x``, ``y``,
``community``, ``links_in``, ``hc_pos``), for the Shell or another tool.

The three largest communities have a color; the rest are gray, because more
colors than that cannot be told apart in a scatter. Every community large
enough to matter is named by its best-placed domain.

Usage::

    python3 usecases/common-crawl/map.py [--data DIR] [--out web-map.svg] [--note TEXT]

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
from collections import Counter, defaultdict
from html import escape
from pathlib import Path

HERE = Path(__file__).resolve().parent
W, H, PAD, HEAD = 1000, 760, 40, 86
SURFACE, INK, MUTED, OTHER = "#ffffff", "#191919", "#666666", "#b4b4b4"
COLORS = ("#257de0", "#f47230", "#00b894")
LABELS = 14


def query(ursa: str, data: Path) -> list[dict]:
    sql = (HERE / "setup.sql").read_text() + (HERE / "queries" / "09-web-map.sql").read_text()
    sql = sql.replace("{data}", data.as_posix())
    out = subprocess.run(
        [ursa, "--no-init", "--format", "csv", f"--command={sql}"], capture_output=True, text=True
    )
    if out.returncode != 0:
        sys.exit(f"map.py: ursa failed:\n{out.stderr.strip()}")
    return list(csv.DictReader(io.StringIO(out.stdout)))


def forward(name: str) -> str:
    """``org.commoncrawl`` as people write it: ``commoncrawl.org``."""
    return ".".join(reversed(name.split(".")))


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--data", type=Path, default=HERE / "sample")
    ap.add_argument("--out", type=Path, default=HERE / "web-map.svg")
    ap.add_argument(
        "--dots",
        type=int,
        help="draw the N best-placed domains only, without their names, and write no CSV:"
        " for a map of real data that is to be committed",
    )
    ap.add_argument("--note", help="the line under the title: say what the data is")
    built = HERE.parent.parent / "target" / "release" / "ursa"
    ap.add_argument(
        "--ursa", default=shutil.which("ursa") or (str(built) if built.exists() else "ursa")
    )
    a = ap.parse_args()
    data = a.data.resolve()
    rows = query(a.ursa, data)
    note = a.note or (
        "Generated data: made-up domains with planted topics, not the real web"
        if data == HERE / "sample"
        else f"Data: {a.data}"
    )

    if not a.dots:
        with open(a.out.with_suffix(".csv"), "w", newline="") as f:
            w = csv.DictWriter(f, rows[0].keys(), lineterminator="\n")
            w.writeheader()
            w.writerows(rows)

    shown = [r for r in rows if not a.dots or int(r["hc_pos"]) <= a.dots]
    xs, ys = (sorted(float(r[k]) for r in shown) for k in ("x", "y"))
    if a.dots:  # a few far-off domains would shrink the rest: fit the middle 99%
        cut = len(shown) // 200
        xs, ys = xs[cut : len(xs) - cut], ys[cut : len(ys) - cut]
    scale = min(
        (W - 2 * PAD) / (max(xs) - min(xs) or 1), (H - HEAD - 2 * PAD) / (max(ys) - min(ys) or 1)
    )
    dx = (W - scale * (max(xs) + min(xs))) / 2
    dy = (H + HEAD - scale * (max(ys) + min(ys))) / 2
    members = Counter(r["community"] for r in rows)
    ranked = sorted(members, key=lambda c: (-members[c], int(c)))
    color = dict(zip(ranked, COLORS, strict=False))
    most = max(int(r["links_in"]) for r in rows) or 1

    dots, spots = [], defaultdict(list)
    for r in reversed(rows):  # best-placed last, so on top
        x, y = float(r["x"]) * scale + dx, float(r["y"]) * scale + dy
        spots[r["community"]].append((int(r["hc_pos"]), x, y, r["name"]))
        size = (1 if a.dots else 2) + 10 * math.sqrt(int(r["links_in"]) / most)
        dot = f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{size:.1f}" '
        dot += f'fill="{color.get(r["community"], OTHER)}"'
        if not a.dots:
            title = f"{forward(r['name'])}: linked by {int(r['links_in']):,} of these domains"
            dots.append(f"{dot}><title>{escape(title)}</title></circle>")
        elif int(r["hc_pos"]) <= a.dots and 0 < x < W and HEAD < y < H:
            dots.append(f"{dot}/>")

    texts, taken = [], []
    for c in ranked[:LABELS]:
        if members[c] < max(5, len(rows) // 200):
            continue
        name = forward(min(spots[c])[3])
        x = sorted(s[1] for s in spots[c])[members[c] // 2]
        y = sorted(s[2] for s in spots[c])[members[c] // 2]
        half = 3.6 * len(name)
        x = min(max(x, PAD + half), W - PAD - half)
        while any(abs(y - v) < 16 and abs(x - u) < half + h for u, v, h in taken):
            y += 4
        taken.append((x, y, half))
        texts.append(f'<text x="{x:.1f}" y="{y:.1f}">{escape(name)}</text>')

    legend, at = [], PAD
    named = [(color[c], f"a community of {members[c]:,}") for c in ranked[: len(COLORS)]]
    rest = len(ranked) - len(named)
    for hue, text in [*named, *([(OTHER, f"{rest:,} smaller communities")] if rest > 0 else [])]:
        legend.append(f'<circle cx="{at + 5}" cy="70" r="5" fill="{hue}"/>')
        legend.append(f'<text x="{at + 16}" y="74" font-size="12" fill="{MUTED}">{text}</text>')
        at += 40 + 7 * len(text)

    count = f"{len(shown):,} of {len(rows):,}" if a.dots else f"{len(rows):,}"
    a.out.write_text(
        "\n".join(
            [
                f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" '
                f'height="{H}" role="img" font-family="system-ui, sans-serif" aria-label="'
                f'{len(rows):,} domains placed by their links. {escape(note)}">',
                f'<rect width="{W}" height="{H}" fill="{SURFACE}"/>',
                f'<text x="{PAD}" y="30" font-size="18" font-weight="600" fill="{INK}">'
                f"{count} domains, placed by who links to whom</text>",
                f'<text x="{PAD}" y="50" font-size="12" fill="{MUTED}">{escape(note)}. '
                "Larger dots are linked by more domains.</text>",
                *legend,
                f'<g fill-opacity="0.8" stroke="{SURFACE}" stroke-width="0.6">',
                *dots,
                "</g>",
                f'<g font-size="13" font-weight="600" text-anchor="middle" fill="{INK}" '
                f'stroke="{SURFACE}" stroke-width="4" paint-order="stroke">',
                *texts,
                "</g>",
                "</svg>",
                "",
            ]
        )
    )
    print(f"wrote {a.out} ({a.out.stat().st_size:,} bytes): {len(rows):,} domains")
    return 0


if __name__ == "__main__":
    sys.exit(main())
