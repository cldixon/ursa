"""Collect who engages with whom on Bluesky over a fixed window, from Jetstream.

Jetstream (https://github.com/bluesky-social/jetstream) is Bluesky's public
event stream as JSON over a WebSocket. This listens to four kinds of record,
likes, reposts, replies and follows, from ``--start`` for ``--hours``, and
writes one row per record made in the window:

- ``src``: the account that liked, reposted, replied or followed;
- ``dst``: the author of the liked, reposted or answered post, or the account
  followed;
- ``kind``: ``like``, ``repost``, ``reply`` or ``follow``;
- ``at``: when Jetstream saw it (UTC).

**No identity is stored.** Accounts arrive as DIDs. Each becomes a 63-bit
number by a keyed hash (BLAKE2b) with a random key, before anything is written.
The key is in ``<out>/.key`` only while a collection is unfinished, so that it
can be resumed, and is deleted at the end: after that nobody can turn a number
back into an account, or tell which number a known account has. No post text,
post address or profile is kept. The numbers match nothing in the ICPSR follow
files, whose ids are de-identified on their own: that is why follows are
collected here too, so that question 10 compares two graphs of one collection.

**What it misses.** Records deleted later (an unlike, an unfollow) stay in:
a delete event does not say what it deleted. Only follows made in the window
are seen, not older ones. Quote posts and mentions are not counted.

**Resuming.** Every ``--flush`` rows go to a new ``part-NNNNN.parquet``, and
``state.json`` then moves on. After a lost connection it asks for the stream
from five seconds before the last event it has and skips what it already has;
after a crash, run the same command again. A server keeps a limited history,
so a start too far back, or a long break, leaves a gap: the first event after
each connection is in ``state.json`` (``connections``) to check against.

    python collect_jetstream.py --out ~/bsky-week --hours 168
    python usecases/bluesky/prep.py --size bsky-5m --interactions ~/bsky-week

Needs ``websockets`` and ``pyarrow``. It has been run against a stand-in server
(``test_collect.py``), never against Bluesky's: see README.md.
"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import os
import secrets
import sys
import time
from pathlib import Path
from urllib.parse import urlencode

HOST = "wss://jetstream2.us-east.bsky.network/subscribe"
KINDS = {
    "app.bsky.feed.like": "like",
    "app.bsky.feed.repost": "repost",
    "app.bsky.feed.post": "reply",  # only posts that answer another
    "app.bsky.graph.follow": "follow",
}
REWIND_US = 5_000_000


def author(uri: object) -> str | None:
    """``at://did:plc:abc/app.bsky.feed.post/3k`` -> ``did:plc:abc``."""
    if not isinstance(uri, str) or not uri.startswith("at://did:"):
        return None
    return uri[len("at://") :].partition("/")[0]


def parse(event: dict) -> tuple[str, str, str] | None:
    """(src DID, dst DID, kind) of a record that joins two accounts, else None."""
    commit = event.get("commit") or {}
    if event.get("kind") != "commit" or commit.get("operation") != "create":
        return None
    kind, record = KINDS.get(commit.get("collection")), commit.get("record") or {}
    src = event.get("did")
    if kind == "follow":
        dst = record.get("subject")
        dst = dst if isinstance(dst, str) and dst.startswith("did:") else None
    elif kind == "reply":
        dst = author(((record.get("reply") or {}).get("parent") or {}).get("uri"))
    elif kind:
        subject = record.get("subject")
        dst = author(subject.get("uri")) if isinstance(subject, dict) else None
    else:
        dst = None
    return (src, dst, kind) if isinstance(src, str) and dst else None


class Collection:
    """The parts, the state file and the key of one window."""

    def __init__(self, out: Path, host: str, start_us: int | None, hours: float):
        self.out, self.rows = out, []
        self.state_file, self.key_file = out / "state.json", out / ".key"
        out.mkdir(parents=True, exist_ok=True)
        if self.state_file.exists():
            self.state = json.loads(self.state_file.read_text())
            if self.state["finished"]:
                sys.exit(f"collect_jetstream.py: {out} is finished; use another --out")
            asked = {"host": host, "hours": hours}
            if start_us is not None:
                asked["start_us"] = start_us
            for k, v in asked.items():
                if self.state[k] != v:
                    sys.exit(f"collect_jetstream.py: {out} was started with {k} {self.state[k]}")
            self.key = self.key_file.read_bytes()
        else:
            start = time.time_ns() // 1000 if start_us is None else start_us
            self.state = {
                "host": host,
                "hours": hours,
                "start_us": start,
                "end_us": start + int(hours * 3600 * 1e6),
                "last_us": start - 1,
                "parts": 0,
                "rows": dict.fromkeys(KINDS.values(), 0),
                "connections": [],
                "finished": False,
            }
            self.key = secrets.token_bytes(32)
            fd = os.open(self.key_file, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            with os.fdopen(fd, "wb") as f:
                f.write(self.key)
            self.save()
        # The newest event seen; state["last_us"] is the newest one written.
        self.seen_us = self.state["last_us"]

    def number(self, did: str) -> int:
        h = hashlib.blake2b(did.encode(), key=self.key, digest_size=8).digest()
        return int.from_bytes(h, "big") >> 1

    def add(self, event: dict) -> bool:
        """Take one event; False when it is past the window."""
        at = event.get("time_us")
        if not isinstance(at, int) or at <= self.seen_us:
            return True
        if at >= self.state["end_us"]:
            return False
        self.seen_us = at
        if found := parse(event):
            src, dst, kind = found
            self.rows.append((self.number(src), self.number(dst), kind, at))
        return True

    def flush(self) -> None:
        import pyarrow as pa
        import pyarrow.parquet as pq

        if self.rows:
            src, dst, kind, at = zip(*self.rows, strict=True)
            table = pa.table(
                {
                    "src": pa.array(src, pa.int64()),
                    "dst": pa.array(dst, pa.int64()),
                    "kind": pa.array(kind, pa.string()),
                    "at": pa.array(at, pa.timestamp("us")),
                }
            )
            part = self.out / f"part-{self.state['parts']:05}.parquet"
            tmp = part.with_suffix(".tmp")
            pq.write_table(table, tmp, compression="zstd")
            tmp.rename(part)  # a crash before save() below writes this part again
            self.state["parts"] += 1
            for k in kind:
                self.state["rows"][k] += 1
            self.rows = []
        self.state["last_us"] = self.seen_us
        self.save()

    def save(self) -> None:
        tmp = self.state_file.with_suffix(".tmp")
        tmp.write_text(json.dumps(self.state, indent=2) + "\n")
        tmp.rename(self.state_file)

    def finish(self) -> None:
        self.flush()
        self.state["finished"] = True
        self.save()
        self.key_file.unlink()


def collect(c: Collection, flush: int, quiet_s: float = 60) -> None:
    from websockets.exceptions import WebSocketException
    from websockets.sync.client import connect

    wait = 1.0
    while True:
        query = [("wantedCollections", k) for k in KINDS]
        query.append(("cursor", max(c.state["start_us"], c.seen_us - REWIND_US)))
        try:
            with connect(f"{c.state['host']}?{urlencode(query)}", max_size=None) as ws:
                first = True
                while True:
                    event = json.loads(ws.recv(timeout=quiet_s))
                    if first:
                        c.state["connections"].append(event.get("time_us"))
                        first, wait = False, 1.0
                    if not c.add(event):
                        return
                    if len(c.rows) >= flush:
                        c.flush()
                        at = dt.datetime.fromtimestamp(c.seen_us / 1e6, dt.UTC)
                        print(
                            f"{at:%Y-%m-%d %H:%M:%S} {sum(c.state['rows'].values()):,} rows",
                            flush=True,
                        )
        except (OSError, TimeoutError, WebSocketException, json.JSONDecodeError) as e:
            c.flush()
            print(f"connection lost ({type(e).__name__}); again in {wait:.0f} s", flush=True)
            time.sleep(wait)
            wait = min(wait * 2, 60)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out", type=Path, required=True, help="a directory of its own")
    ap.add_argument("--start", help="UTC, e.g. 2027-01-04T00:00 (default: now)")
    ap.add_argument("--hours", type=float, default=168, help="default 168, seven days")
    ap.add_argument("--host", default=HOST, help=f"default {HOST}")
    ap.add_argument("--flush", type=int, default=1_000_000, help="rows per file")
    a = ap.parse_args()
    start = None
    if a.start:
        t = dt.datetime.fromisoformat(a.start)
        start = int((t if t.tzinfo else t.replace(tzinfo=dt.UTC)).timestamp() * 1e6)
    c = Collection(a.out.expanduser(), a.host, start, a.hours)
    collect(c, a.flush)
    c.finish()
    print(f"finished: {c.state['rows']} in {c.state['parts']} files under {a.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
