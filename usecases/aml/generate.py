"""Generate a small ledger of transfers with planted laundering patterns and
known answers, in the file formats of IBM's "Transactions for Anti Money
Laundering" dataset. The data is made up: no bank, account or person in it is
real, and nothing in it is IBM's.

It writes three files:

- ``Trans.csv``: one row per transfer, with the header of ``HI-Small_Trans.csv``
  (``Timestamp, From Bank, Account, To Bank, Account, Amount Received,
  Receiving Currency, Amount Paid, Payment Currency, Payment Format, Is
  Laundering``; times to the minute, as in the original).
- ``Patterns.txt``: the ground truth, each planted attempt as a block between
  ``BEGIN LAUNDERING ATTEMPT - <TYPE>`` and ``END LAUNDERING ATTEMPT``, holding
  its rows of ``Trans.csv``, as ``HI-Small_Patterns.txt`` does.
- ``Decoys.txt``: the same layout for shapes that look like laundering and are
  not (``Is Laundering`` is 0).

Planted (laundering), five attempts of each cycle length and so on:

- ``CYCLE``: 2 to 6 accounts, each transfer later than the last, within 72 h.
- ``SCATTER-GATHER``: one account pays 4 to 9 others, each of which later pays
  the same collector, within 72 h.
- ``GATHER-SCATTER``: 4 to 8 accounts pay a hub within 24 h, and the hub then
  pays 4 to 8 others within 24 h.
- ``PASS-THROUGH``: a chain of 3 to 8 transfers, each within 2 h of the last,
  passing on 90% to 100% of the money. (This name is ours: IBM's files have no
  such type.)

Decoys: cycles whose times never run in order round the ring; cycles in order
but slower than 72 h; honest refunds (which do fit the cycle-of-2 rule: these
are deliberate false alarms); fans that never gather; collectors paid before
the scatter; hubs that pay out before they collect; slow chains; and quick
chains whose amounts do not match. The rest is background: ordinary transfers
between accounts, a few of them busy.

The seed is fixed and only ``random.random()`` is used, so the files are the
same on every Python version.

Usage::

    python3 usecases/aml/generate.py --out DIR [--seed 120]
        [--accounts 2000] [--background 10000]
"""

from __future__ import annotations

import argparse
import math
import random
from datetime import datetime, timedelta
from pathlib import Path

HEADER = (
    "Timestamp,From Bank,Account,To Bank,Account,Amount Received,Receiving Currency,"
    "Amount Paid,Payment Currency,Payment Format,Is Laundering"
)
START = datetime(2022, 9, 1)
MINUTES = 30 * 24 * 60
HOUR = 60
CYCLE_WINDOW = 72 * HOUR
FAN_WINDOW = 24 * HOUR
HOP = 2 * HOUR
FORMATS = ("ACH", "Cheque", "Credit Card", "Wire", "Cash")


class Ledger:
    def __init__(self, seed: int, accounts: int):
        self.rng = random.Random(seed)
        self.rows: list[tuple] = []  # (minute, src, dst, amount, format, laundering)
        self.blocks: list[tuple[str, str, list[int]]] = []  # (file, title, row numbers)
        seen: set[str] = set()
        self.accounts = []
        while len(self.accounts) < accounts:
            name = f"8{self.below(16**8):08X}"
            if name not in seen:
                seen.add(name)
                self.accounts.append((f"{1 + self.below(40):03d}", name))

    # Everything random goes through random(), whose sequence Python guarantees.
    def below(self, n: int) -> int:
        return int(self.rng.random() * n)

    def between(self, lo: int, hi: int) -> int:
        return lo + self.below(hi - lo + 1)

    def pick(self, n: int) -> list[int]:
        """n different accounts."""
        out: list[int] = []
        while len(out) < n:
            a = self.below(len(self.accounts))
            if a not in out:
                out.append(a)
        return out

    def times(self, n: int, lo: int, hi: int) -> list[int]:
        """n different minutes in [lo, hi], in order."""
        out: set[int] = set()
        while len(out) < n:
            out.add(self.between(lo, hi))
        return sorted(out)

    def amount(self) -> float:
        u, v = 1.0 - self.rng.random(), self.rng.random()
        z = math.sqrt(-2 * math.log(u)) * math.cos(2 * math.pi * v)
        return round(math.exp(6.5 + 1.3 * z) + 1, 2)

    def pay(self, minute: int, src: int, dst: int, amount: float, bad: int = 0) -> int:
        fmt = "ACH" if bad else FORMATS[self.below(len(FORMATS))]
        self.rows.append((minute, src, dst, round(amount, 2), fmt, bad))
        return len(self.rows) - 1

    def block(self, kind: str, note: str, rows: list[int], bad: int) -> None:
        self.blocks.append(("Patterns.txt" if bad else "Decoys.txt", f"{kind}: {note}", rows))

    # --- shapes -------------------------------------------------------------

    def ring(self, times: list[int], kind: str, note: str, bad: int) -> None:
        """A ring whose i-th transfer happens at times[i]."""
        who = self.pick(len(times))
        amount = 5000 + 20000 * self.rng.random()
        rows = []
        for i, t in enumerate(times):
            rows.append(self.pay(t, who[i], who[(i + 1) % len(who)], amount, bad))
            amount *= 1 - 0.05 * self.rng.random()
        self.block(kind, note, rows, bad)

    def scatter_gather(self, n: int, kind: str, bad: int, backwards: bool = False) -> None:
        a, b, *mids = self.pick(n + 2)
        t0 = self.between(0, MINUTES - CYCLE_WINDOW - 1)
        first = self.times(n, t0, t0 + CYCLE_WINDOW // 2 - 1)
        second = self.times(n, t0 + CYCLE_WINDOW // 2, t0 + CYCLE_WINDOW)
        if backwards:
            first, second = second, first
        rows = []
        for m, t1, t2 in zip(mids, first, second, strict=True):
            amount = 2000 + 7000 * self.rng.random()
            rows.append(self.pay(t1, a, m, amount, bad))
            rows.append(self.pay(t2, m, b, amount * (1 - 0.05 * self.rng.random()), bad))
        self.block(kind, f"{n} accounts in the middle", rows, bad)

    def gather_scatter(self, n: int, k: int, kind: str, bad: int, backwards: bool = False) -> None:
        hub, *rest = self.pick(1 + n + k)
        t = self.between(FAN_WINDOW, MINUTES - FAN_WINDOW - 1)
        into = self.times(n, t - FAN_WINDOW // 2, t)
        out = self.times(k, t + 1, t + FAN_WINDOW // 2)
        if backwards:
            into, out = (
                self.times(n, t + 1, t + FAN_WINDOW // 2),
                self.times(k, t - FAN_WINDOW // 2, t),
            )
        rows, total = [], 0.0
        for s, at in zip(rest[:n], into, strict=True):
            amount = 2000 + 7000 * self.rng.random()
            total += amount
            rows.append(self.pay(at, s, hub, amount, bad))
        for d, at in zip(rest[n:], out, strict=True):
            rows.append(self.pay(at, hub, d, total * 0.97 / k, bad))
        self.block(kind, f"{n} in, {k} out", rows, bad)

    def chain(self, n: int, kind: str, bad: int, slow: bool = False, uneven: bool = False) -> None:
        who = self.pick(n + 1)
        amount = 3000 + 9000 * self.rng.random()
        t = self.between(0, MINUTES - n * 24 * HOUR - 1)
        rows = []
        for i in range(n):
            rows.append(self.pay(t, who[i], who[i + 1], amount, bad))
            t += self.between(20 * HOUR, 24 * HOUR) if slow else self.between(3, HOP)
            keep = 0.4 + 0.3 * self.rng.random() if uneven else 0.91 + 0.08 * self.rng.random()
            amount *= keep
        self.block(kind, f"{n} transfers", rows, bad)


def build(seed: int, accounts: int = 2000, background: int = 10000) -> Ledger:
    g = Ledger(seed, accounts)

    # Background: a tenth of the accounts are busy and take half the traffic.
    busy = accounts // 10
    while len(g.rows) < background:
        src = g.below(busy) if g.rng.random() < 0.3 else g.below(accounts)
        dst = g.below(busy) if g.rng.random() < 0.5 else g.below(accounts)
        # A few transfers from an account to itself, as in IBM's files.
        if src == dst or g.rng.random() < 0.01:
            dst = src
        g.pay(g.below(MINUTES), src, dst, g.amount())

    # Laundering.
    for k in range(2, 7):
        for _ in range(5):
            t0 = g.between(0, MINUTES - CYCLE_WINDOW - 1)
            g.ring(g.times(k, t0, t0 + CYCLE_WINDOW), "CYCLE", f"{k} transfers", 1)
    for n in (4, 4, 5, 5, 6, 7, 8, 9):
        g.scatter_gather(n, "SCATTER-GATHER", 1)
    for n, k in ((4, 4), (4, 6), (5, 5), (5, 8), (6, 4), (7, 7), (8, 5), (8, 8)):
        g.gather_scatter(n, k, "GATHER-SCATTER", 1)
    for n in (3, 3, 4, 4, 5, 5, 6, 6, 7, 8):
        g.chain(n, "PASS-THROUGH", 1)

    # Decoys.
    for k in range(3, 7):
        for _ in range(5):
            # Latest first round the ring: in no rotation do the times run in
            # order when there are three transfers or more.
            t0 = g.between(0, MINUTES - CYCLE_WINDOW - 1)
            times = g.times(k, t0, t0 + CYCLE_WINDOW)[::-1]
            g.ring(times, "CYCLE OUT OF ORDER", f"{k} transfers", 0)
    for k in range(2, 7):
        for _ in range(3):
            # In order, but five days from the first transfer to the last.
            step = max(24 * HOUR, 120 * HOUR // (k - 1))
            t0 = g.between(0, MINUTES - step * (k - 1) - 1)
            g.ring([t0 + i * step for i in range(k)], "CYCLE TOO SLOW", f"{k} transfers", 0)
    for _ in range(6):
        a, b = g.pick(2)
        t = g.between(0, MINUTES - CYCLE_WINDOW - 1)
        amount = g.amount()
        rows = [g.pay(t, a, b, amount), g.pay(t + g.between(60, 48 * HOUR), b, a, amount)]
        g.block("REFUND", "2 transfers", rows, 0)
    for n in (5, 6, 7, 8, 9, 10):
        a, *mids = g.pick(n + 1)
        t0 = g.between(0, MINUTES - FAN_WINDOW - 1)
        rows = [
            g.pay(t, a, m, g.amount())
            for m, t in zip(mids, g.times(n, t0, t0 + FAN_WINDOW), strict=True)
        ]
        g.block("FAN-OUT ONLY", f"{n} transfers", rows, 0)
    for n in (4, 5, 6, 7):
        g.scatter_gather(n, "GATHERED BEFORE SCATTERED", 0, backwards=True)
    for n in (4, 5, 6, 7):
        g.gather_scatter(n, n, "PAID OUT BEFORE COLLECTED", 0, backwards=True)
    for n in (3, 4, 5, 6):
        g.chain(n, "SLOW CHAIN", 0, slow=True)
    for n in (3, 4, 5, 6):
        g.chain(n, "UNEVEN CHAIN", 0, uneven=True)
    return g


def write(g: Ledger, out: Path) -> None:
    out.mkdir(parents=True, exist_ok=True)

    def line(row: tuple) -> str:
        minute, src, dst, amount, fmt, bad = row
        at = (START + timedelta(minutes=minute)).strftime("%Y/%m/%d %H:%M")
        (fb, fa), (tb, ta) = g.accounts[src], g.accounts[dst]
        return f"{at},{fb},{fa},{tb},{ta},{amount:.2f},US Dollar,{amount:.2f},US Dollar,{fmt},{bad}"

    order = sorted(range(len(g.rows)), key=lambda i: (g.rows[i][0], i))
    with open(out / "Trans.csv", "w", newline="\n") as f:
        f.write(HEADER + "\n")
        f.writelines(line(g.rows[i]) + "\n" for i in order)
    for name in ("Patterns.txt", "Decoys.txt"):
        word = "LAUNDERING ATTEMPT" if name == "Patterns.txt" else "DECOY"
        with open(out / name, "w", newline="\n") as f:
            for file, title, rows in g.blocks:
                if file == name:
                    f.write(f"BEGIN {word} - {title}\n")
                    f.writelines(
                        line(g.rows[i]) + "\n" for i in sorted(rows, key=lambda i: g.rows[i][0])
                    )
                    f.write(f"END {word} - {title.split(':')[0]}\n\n")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--seed", type=int, default=120)
    ap.add_argument("--accounts", type=int, default=2000)
    ap.add_argument("--background", type=int, default=10000, help="ordinary transfers")
    a = ap.parse_args()
    g = build(a.seed, a.accounts, a.background)
    write(g, a.out)
    bad = sum(r[5] for r in g.rows)
    print(f"{len(g.rows):,} transfers, {bad:,} of them laundering, {len(g.blocks)} planted shapes")


if __name__ == "__main__":
    main()
