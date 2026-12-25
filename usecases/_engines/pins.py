"""The pinned engine versions (``pins.toml``), for Python and for shell scripts.

    uv pip install -p VENV/bin/python $(python3 usecases/_engines/pins.py)
    python3 usecases/_engines/pins.py gap.commit

Standard library only (Python 3.11 or later, for ``tomllib``).
"""

from __future__ import annotations

import sys
from pathlib import Path

import tomllib

PINS = tomllib.loads((Path(__file__).resolve().parent / "pins.toml").read_text())


def requirements() -> list[str]:
    return [f"{name}=={version}" for name, version in PINS["python"].items()]


def main(argv: list[str]) -> int:
    if not argv:
        print(" ".join(requirements()))
        return 0
    table, _, key = argv[0].partition(".")
    print(PINS[table][key])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
