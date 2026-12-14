#!/usr/bin/env python3
"""Build a fresh workspace for one agent run.

    python3 evals/agent-usability/prepare.py OUT_DIR [--cases id,id] [--docs local|live]

OUT_DIR gets:
  TASKS.md        the brief and every case's prompt and answer shape
  answers.json    {} for the agent to fill in
  log.md          a template for the agent's notes on each case
  data files      every file the chosen cases name, flat in OUT_DIR
  docs/           (--docs local) a copy of the public docs as Markdown:
                  the docs site's pages and the README, as ursagraph.dev serves them

The agent needs `ursa` on its PATH; this script does not install it. Standard
library only, Python 3.11+.
"""

import argparse
import json
import shutil
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
SITE_DOCS = REPO / "site" / "src" / "content" / "docs" / "docs"


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("out", type=Path)
    ap.add_argument("--cases", help="comma-separated case ids (default: all)")
    ap.add_argument(
        "--docs",
        choices=["local", "live"],
        default="local",
        help="local: copy the docs into OUT/docs; live: point the agent at ursagraph.dev",
    )
    a = ap.parse_args()

    cases = tomllib.loads((HERE / "cases.toml").read_text())["case"]
    if a.cases:
        keep = set(a.cases.split(","))
        cases = [c for c in cases if c["id"] in keep]

    out = a.out.resolve()
    if out.exists() and any(out.iterdir()):
        raise SystemExit(f"{out} is not empty")
    out.mkdir(parents=True, exist_ok=True)

    for f in sorted({f for c in cases for f in c["files"]}):
        src = (REPO / f) if f.startswith("datasets/") else (HERE / f)
        shutil.copy(src, out / Path(f).name)

    if a.docs == "local":
        docs = out / "docs"
        shutil.copytree(SITE_DOCS, docs)
        shutil.copy(REPO / "README.md", docs / "README.md")
        docs_line = (
            "Ursa's public documentation (the pages of https://ursagraph.dev/docs/ and the "
            "project README) is copied as Markdown into `docs/`, because this machine "
            "cannot reach the website."
        )
    else:
        docs_line = "Ursa's public documentation is at https://ursagraph.dev/docs/."

    brief = (HERE / "brief.md").read_text().replace("{{DOCS}}", docs_line)
    parts = [brief, "\n## The tasks\n"]
    for c in cases:
        parts.append(
            f"### {c['id']}\n\nFiles: {', '.join('`' + Path(f).name + '`' for f in c['files'])}\n"
        )
        parts.append(c["prompt"].strip() + "\n")
        parts.append(f"Answer shape: `{c['answer']}`\n")
    (out / "TASKS.md").write_text("\n".join(parts))
    (out / "answers.json").write_text("{}\n")
    log = ["# Run log\n"]
    for c in cases:
        log.append(
            f"## {c['id']}\n\n- Attempts (ursa invocations):\n- Errors hit:\n"
            "- Docs used (file and section):\n- Docs that misled or were missing:\n"
            "- Where I got stuck:\n- Confidence (low/medium/high):\n"
        )
    (out / "log.md").write_text("\n".join(log))
    print(json.dumps({"workspace": str(out), "cases": [c["id"] for c in cases]}))


if __name__ == "__main__":
    main()
