"""``collect_jetstream.py`` against a stand-in server on this machine, which
sends made-up events in Jetstream's documented format, drops the connection
once, and replays from the cursor.

    python usecases/bluesky/test_collect.py        # needs websockets and pyarrow
"""

import json
import tempfile
import threading
import unittest
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

import collect_jetstream as cj
import pyarrow.parquet as pq
from websockets.sync.server import serve

START = 1_700_000_000_000_000
HOUR = 3_600_000_000


def event(at: int, did: str, collection: str, record: dict | None, operation: str = "create"):
    commit = {"rev": "r", "operation": operation, "collection": collection, "rkey": str(at)}
    if record is not None:
        commit |= {"record": record, "cid": "c"}
    return {"did": did, "time_us": at, "kind": "commit", "commit": commit}


def post(did: str) -> dict:
    return {"uri": f"at://{did}/app.bsky.feed.post/3k", "cid": "c"}


def stream() -> list[dict]:
    a, b, c = "did:plc:aaa", "did:plc:bbb", "did:web:ccc.example"
    step = HOUR // 10
    like, repost = "app.bsky.feed.like", "app.bsky.feed.repost"
    feed, follow = "app.bsky.feed.post", "app.bsky.graph.follow"
    events = [
        event(0, a, like, {"subject": post(b)}),
        event(0, b, follow, {"subject": c}),
        event(0, a, feed, {"text": "x", "reply": {"root": post(c), "parent": post(b)}}),
        event(0, a, feed, {"text": "not a reply"}),
        event(0, a, like, None, "delete"),
        {"did": a, "time_us": 0, "kind": "identity", "identity": {"did": a}},
        event(0, c, repost, {"subject": post(a)}),
        event(0, a, like, {"subject": post(b)}),
        event(0, c, like, {"subject": "malformed"}),
        event(0, a, like, {"subject": post(c)}),
        event(0, a, like, {"subject": post(c)}),  # at the end of the window: left out
    ]
    for i, e in enumerate(events):
        e["time_us"] = START + i * step
    return events


class Collect(unittest.TestCase):
    def test_window(self):
        asked = []

        def handler(ws):
            query = parse_qs(urlsplit(ws.request.path).query)
            asked.append(query)
            for i, e in enumerate(stream()):
                if e["time_us"] >= int(query["cursor"][0]):
                    if len(asked) == 1 and i == 5:
                        return  # drops the connection
                    ws.send(json.dumps(e))

        with serve(handler, "127.0.0.1", 0) as server, tempfile.TemporaryDirectory() as tmp:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            host = f"ws://127.0.0.1:{server.socket.getsockname()[1]}/subscribe"
            c = cj.Collection(Path(tmp) / "w", host, START, 1)
            cj.collect(c, flush=2, quiet_s=5)
            key = c.key
            self.assertTrue(c.key_file.exists())
            c.finish()
            server.shutdown()

            self.assertEqual(set(asked[0]["wantedCollections"]), set(cj.KINDS))
            self.assertEqual(int(asked[1]["cursor"][0]), START + 4 * HOUR // 10 - cj.REWIND_US)
            self.assertFalse((c.out / ".key").exists())
            self.assertEqual(c.state["rows"], {"like": 3, "repost": 1, "reply": 1, "follow": 1})
            parts = sorted(c.out.glob("*.parquet"))
            self.assertEqual(len(parts), c.state["parts"])
            rows = [r for p in parts for r in pq.read_table(p).to_pylist()]
            self.assertEqual(
                [r["kind"] for r in rows], ["like", "follow", "reply", "repost", "like", "like"]
            )
            number = {}
            for name in ("did:plc:aaa", "did:plc:bbb", "did:web:ccc.example"):
                number[name] = c.number(name)
            a, b, w = number.values()
            self.assertEqual(
                [(r["src"], r["dst"]) for r in rows],
                [(a, b), (b, w), (a, b), (w, a), (a, b), (a, w)],
            )
            stored = b"".join(p.read_bytes() for p in c.out.iterdir())
            self.assertNotIn(b"did:", stored)
            self.assertNotIn(key, stored)
            with self.assertRaises(SystemExit):
                cj.Collection(c.out, host, START, 1)

    def test_resume(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            one = cj.Collection(out, "ws://x", START, 1)
            events = stream()
            for e in events[:4]:
                one.add(e)
            one.flush()
            one.add(events[7])  # not written: the crash loses it, the replay brings it
            two = cj.Collection(out, "ws://x", START, 1)
            self.assertEqual(one.number("did:plc:aaa"), two.number("did:plc:aaa"))
            for e in events:
                if not two.add(e):
                    break
            two.finish()
            self.assertEqual(sum(two.state["rows"].values()), 6)


if __name__ == "__main__":
    unittest.main()
