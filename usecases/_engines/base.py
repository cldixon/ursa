"""``benchmarks/compare/``'s ``cell.py`` and ``compare.py``, imported from where
they are: the shared engines reuse their parameters, their igraph, rustworkx and
NetworkX code, the process limits and the correctness checks.

Loaded by path, under names of their own, because a use case's own
``compare.py`` or ``cell.py`` may already be on ``sys.path``.
"""

from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

COMPARE_DIR = Path(__file__).resolve().parents[2] / "benchmarks" / "compare"


def _load(name: str, path: Path):
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


cell = _load("_ursa_base_cell", COMPARE_DIR / "cell.py")


def compare():
    """``benchmarks/compare/compare.py``. It does ``import cell``: give it ours."""
    if "_ursa_base_compare" in sys.modules:
        return sys.modules["_ursa_base_compare"]
    path, held = list(sys.path), sys.modules.get("cell")
    sys.modules["cell"] = cell
    try:
        return _load("_ursa_base_compare", COMPARE_DIR / "compare.py")
    finally:
        sys.path[:] = path
        if held is None:
            sys.modules.pop("cell", None)
        else:
            sys.modules["cell"] = held
