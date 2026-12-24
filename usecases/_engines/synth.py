"""A generated graph of exactly ``--edges`` distinct directed edges, for testing
the adapters at size. It models nothing.

Both ends are drawn with a skew (a uniform number raised to ``--skew``, times
the node count), so a few nodes have most of the edges, then shuffled so that a
node's id says nothing about its degree. The same seed gives the same graph::

    python synth.py --edges 1000000 --nodes 100000 --out /tmp/engines/synth-1m
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import numpy as np
from prep import prepare


def generate(n: int, m: int, skew: float, seed: int) -> tuple[np.ndarray, np.ndarray]:
    rng = np.random.default_rng(seed)
    keys = np.empty(0, dtype=np.int64)
    for _ in range(100):
        s = (n * rng.random(m) ** skew).astype(np.int64)
        d = (n * rng.random(m) ** skew).astype(np.int64)
        keys = np.unique(np.concatenate([keys, (s * n + d)[s != d]]))
        if len(keys) >= m:
            break
    else:
        raise SystemExit("synth.py: too few nodes for that many distinct edges")
    keys = rng.permutation(keys)[:m]
    names = rng.permutation(n)
    return names[keys // n], names[keys % n]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--edges", type=int, default=1_000_000)
    ap.add_argument("--nodes", type=int, default=100_000)
    ap.add_argument("--skew", type=float, default=2.0)
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--out", required=True, type=Path)
    a = ap.parse_args()
    src, dst = generate(a.nodes, a.edges, a.skew, a.seed)
    # Every node is listed, so nodes on no edge are part of the test.
    meta = prepare(
        src,
        dst,
        a.out,
        nodes=np.arange(a.nodes),
        synthetic_weights=True,
        origin=f"synth.py --edges {a.edges} --nodes {a.nodes} --skew {a.skew} --seed {a.seed}",
    )
    print(json.dumps(meta))
    return 0


if __name__ == "__main__":
    sys.exit(main())
