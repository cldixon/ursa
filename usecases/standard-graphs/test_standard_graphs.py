"""Tests of the parts a run on a real graph does not reach: files that are cut
short or wrong, the download, and answers that must fail the validator.
Made-up graphs, written in exactly the formats the publishers use, plus LDBC's
own two examples.

    python usecases/standard-graphs/test_standard_graphs.py      # needs networkx

Not part of CI, which runs ``run.py`` and ``compare/compare.py`` on the sample.
"""

from __future__ import annotations

import contextlib
import functools
import gzip
import hashlib
import http.server
import io
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
from pathlib import Path
from typing import ClassVar

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import fetch  # noqa: E402
import fixture  # noqa: E402
import prep  # noqa: E402
import validate  # noqa: E402

URSA = os.environ.get("URSA") or prep.default_ursa()
GRAPHALYTICS = HERE / "sample" / "graphalytics"


def rows(path: Path, columns: str) -> list[tuple]:
    got = prep.run_ursa(URSA, f"SELECT {columns} FROM {prep.quoted(path)} ORDER BY {columns}")
    return [tuple(map(float, r)) for r in got]


def pack(src: Path, archive: Path) -> bool:
    """``src`` as a ``.tar.zst``; False where nothing here can write one."""
    tar = io.BytesIO()
    with tarfile.open(fileobj=tar, mode="w") as t:
        for f in sorted(src.iterdir()):
            t.add(f, arcname=f.name)
    try:
        from compression import zstd
    except ImportError:
        if not shutil.which("zstd"):
            return False
        subprocess.run(["zstd", "-q", "-o", str(archive)], input=tar.getvalue(), check=True)
    else:
        archive.write_bytes(zstd.compress(tar.getvalue()))
    return True


class Base(unittest.TestCase):
    def setUp(self):
        self.dir = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.nodes, self.edges = fixture.generate()

    def convert(self, src: prep.Source) -> tuple[Path, dict]:
        out = self.dir / "out"
        shutil.rmtree(out, ignore_errors=True)
        return out, prep.convert(URSA, "test", src, out, quiet=True)

    def refused(self, call, *words: str) -> None:
        with self.assertRaises(SystemExit) as e:
            call()
        for w in words:
            self.assertIn(w, str(e.exception))


class Formats(Base):
    def test_snap_directed(self):
        f = self.dir / "a.txt.gz"
        fixture.write_snap(f, self.edges)
        out, got = self.convert(prep.snap(f, {"directed": True}))
        self.assertEqual(rows(out / "edges.parquet", "src, dst"), [e[:2] for e in self.edges])
        # An edge list cannot say that a node has no edges.
        self.assertEqual(got["nodes"], fixture.NODES - fixture.ALONE)

    def test_snap_undirected_each_edge_once(self):  # com-LiveJournal, com-Orkut
        once = sorted({(min(s, d), max(s, d), 1.0) for s, d, _ in self.edges})
        f = self.dir / "a.ungraph.txt.gz"
        fixture.write_snap(f, once)
        for distinct in (True, False):
            out, got = self.convert(prep.snap(f, {"directed": False, "distinct": distinct}))
            want = sorted({(s, d) for a, b, _ in once for s, d in ((a, b), (b, a))})
            self.assertEqual(rows(out / "edges.parquet", "src, dst"), want)
            self.assertEqual((got["file_edges"], got["repeats"]), (len(once), 0))

    def test_snap_undirected_both_ways_with_self_loops(self):  # ca-GrQc
        both = {(s, d) for a, b, _ in self.edges for s, d in ((a, b), (b, a))}
        f = self.dir / "a.txt.gz"
        fixture.write_snap(f, sorted((s, d, 1.0) for s, d in both | {(5, 5), (9, 9)}))
        out, got = self.convert(prep.snap(f, {"directed": False}))
        self.assertEqual(rows(out / "edges.parquet", "src, dst"), sorted(both))
        self.assertEqual((got["self_loops"], got["repeats"]), (2, len(both)))

    def test_snap_without_header_and_with_spaces(self):  # email-Eu-core
        f = self.dir / "a.txt.gz"
        # 5000 is only on a self-loop: it stays a node.
        fixture.write_snap(f, [*self.edges, (5000, 5000, 1.0)], header=False, sep=" ")
        out, got = self.convert(prep.snap(f, {"directed": True}))
        self.assertEqual(rows(out / "edges.parquet", "src, dst"), [e[:2] for e in self.edges])
        self.assertEqual(got["nodes"], fixture.NODES - fixture.ALONE + 1)

    def test_dimacs(self):
        s, d, w = self.edges[0]
        fixture.write_dimacs(self.dir, "a", self.nodes, [*self.edges, (s, d, w + 7)])
        src = prep.dimacs(self.dir / "a.gr.gz", self.dir / "a.co.gz")
        out, got = self.convert(src)
        # Of two arcs between the same nodes the shorter is kept.
        self.assertEqual(rows(out / "edges.parquet", "src, dst, weight"), self.edges)
        self.assertEqual((got["nodes"], got["repeats"]), (fixture.NODES, 1))
        self.assertEqual(rows(out / "coords.parquet", "id, lon, lat")[0], (1, -73.0001, 41.0001))

    def test_graphalytics(self):
        d = self.dir / "g"
        fixture.write_graphalytics(d, "g", self.nodes, self.edges, root=50)
        out, _ = self.convert(prep.graphalytics(d))
        self.assertEqual(rows(out / "edges.parquet", "src, dst, weight"), self.edges)
        self.assertEqual(rows(out / "nodes.parquet", "id"), [(v,) for v in self.nodes])
        self.assertEqual(rows(out / "roots.parquet", "n, id")[0], (1, 50))

    def test_cut_short_is_refused(self):
        f = self.dir / "a.txt.gz"
        fixture.write_snap(f, self.edges)
        whole = gzip.decompress(f.read_bytes()).splitlines(keepends=True)
        f.write_bytes(gzip.compress(b"".join(whole[:-100])))
        src = prep.snap(f, {"directed": True})
        self.refused(lambda: self.convert(src), "7,291 edges", "its header says 7,391")
        fixture.write_dimacs(self.dir, "a", self.nodes, self.edges)
        gr = self.dir / "a.gr.gz"
        gr.write_bytes(gr.read_bytes()[:-2000])  # the gzip stream itself is cut
        src = prep.dimacs(gr, None)
        self.refused(lambda: self.convert(src))

    def test_an_edge_to_no_node_is_refused(self):
        d = self.dir / "g"
        fixture.write_graphalytics(d, "g", self.nodes, self.edges, root=1)
        (d / "g.v").write_text("".join(f"{v}\n" for v in [*self.nodes[1:], 9999]))
        src = prep.graphalytics(d)
        self.refused(lambda: self.convert(src), "end at an id that is not a node")


class Reference(Base):
    def test_our_reference_is_ldbcs(self):
        """``fixture.reference`` gives LDBC's own published answers."""
        for name in ("example-directed", "example-undirected"):
            base = GRAPHALYTICS / name / name
            p = prep.properties(base.with_suffix(".properties"))
            nodes = [int(x) for x in base.with_suffix(".v").read_text().split()]
            edges = [
                (int(s), int(d), float(w))
                for s, d, w in map(str.split, base.with_suffix(".e").read_text().splitlines())
            ]
            got = fixture.reference(
                nodes,
                edges,
                directed=p["directed"] == "true",
                root=int(p["bfs.source-vertex"]),
                pr_rounds=int(p["pr.num-iterations"]),
                cdlp_rounds=int(p["cdlp.max-iterations"]),
            )
            for algo, values in got.items():
                text = Path(f"{base}-{algo}").read_text().splitlines()
                for v, x in map(str.split, text):
                    with self.subTest(graph=name, algo=algo, v=v):
                        self.assertAlmostEqual(values[int(v)], float(x), places=12)
                self.assertEqual(len(text), len(values))


class Validator(Base):
    def check(self, rule: str, want: str, got: str) -> tuple[bool, str]:
        a, b = self.dir / "expected", self.dir / "actual.csv"
        a.write_text(want)
        b.write_text(got)
        return validate.compare(URSA, a, b, rule)

    def test_rules(self):
        far = fixture.UNREACHED
        three = "1 1\n2 1\n3 1\n4 2\n5 2\n6 3\n"
        for rule, want, got, ok in (
            ("exact", "1 0\n2 3\n", "2 3\n1 0\n", True),
            ("exact", "1 0\n2 3\n", "1 0\n2 4\n", False),
            ("exact", f"1 0\n2 {far}\n", f"1 0\n2 {far - 1}\n", False),
            # The specification's own examples of an equivalence match.
            ("equivalence", three, "1 81\n2 81\n3 81\n4 32\n5 32\n6 12\n", True),
            ("equivalence", three, "1 31\n2 52\n3 31\n4 31\n5 31\n6 74\n", False),
            ("equivalence", "1 1\n2 2\n", "1 5\n2 5\n", False),
            ("equivalence", "1 5\n2 5\n", "1 1\n2 2\n", False),
            ("epsilon", "1 0\n2 0.3\n4 0.23\n", "1 0\n2 0.30002\n4 0.229997\n", True),
            ("epsilon", "1 0\n2 0.45\n", "1 0.000001\n2 0.45\n", False),
            ("epsilon", "1 0\n2 0.45\n", "1 0\n2 0.46\n", False),
            ("epsilon", "1 0\n2 Infinity\n", "1 0\n2 Infinity\n", True),
            ("epsilon", "1 0\n2 Infinity\n", "1 0\n2 1.79769e+308\n", False),
            ("epsilon", "1 0\n2 5\n", "1 0\n2 Infinity\n", False),
            ("exact", "1 0\n2 3\n", "1 0\n", False),
            ("exact", "1 0\n2 3\n", "1 0\n3 3\n", False),
            ("exact", "1 0\n2 3\n", "1 0\n1 0\n", False),
        ):  # fmt: skip
            with self.subTest(rule=rule, want=want, got=got):
                self.assertEqual(self.check(rule, want, got)[0], ok)

    def test_a_wrong_reference_fails(self):
        d = self.dir / "example-directed"
        shutil.copytree(GRAPHALYTICS / "example-directed", d)
        f = d / "example-directed-SSSP"
        f.write_text(f.read_text().replace("3 5.0", "3 5.1"))
        (d / "example-directed-WCC").unlink()
        got = {r["algorithm"]: r["status"] for r in validate.validate(URSA, d)}
        self.assertEqual(
            got,
            {"BFS": "pass", "CDLP": "pass", "LCC": "pass", "PR": "pass",
             "SSSP": "FAIL", "WCC": "no reference"},
        )  # fmt: skip


class Server(http.server.SimpleHTTPRequestHandler):
    """Answers ``Range``, and cuts the first answer for each file in half."""

    cut: ClassVar[set[str]] = set()

    def log_message(self, *_):
        pass

    def do_GET(self):
        f = Path(self.translate_path(self.path))
        if not f.is_file():
            return self.send_error(404)
        body, start = f.read_bytes(), 0
        if r := self.headers.get("Range"):
            start = int(r.removeprefix("bytes=").rstrip("-"))
        self.send_response(206 if start else 200)
        self.send_header("Content-Length", str(len(body) - start))
        self.end_headers()
        if self.path not in self.cut:
            self.cut.add(self.path)
            body = body[: len(body) // 2]
        self.wfile.write(body[start:])


class Fetch(Base):
    def setUp(self):
        super().setUp()
        self.web = self.dir / "web"
        self.web.mkdir()
        Server.cut = set()
        handler = functools.partial(Server, directory=str(self.web))
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.url = f"http://127.0.0.1:{server.server_port}"
        os.environ["no_proxy"] = "127.0.0.1"

    def source(self, name: str, sha: str = "") -> dict:
        return {"file": name, "url": f"{self.url}/{name}", "page": "p", "licence": "l",
                "snapshot": "s", "sha256": sha, "manual": False}  # fmt: skip

    def get(self, *sources: dict) -> tuple[int, str]:
        said = io.StringIO()
        with contextlib.redirect_stdout(said), contextlib.redirect_stderr(io.StringIO()):
            return fetch.fetch(list(sources), self.dir / "raw"), said.getvalue()

    def test_continue_and_pin(self):
        body = os.urandom(3_000_000)
        (self.web / "a.gz").write_bytes(body)
        sha = hashlib.sha256(body).hexdigest()
        loose, said = self.get(self.source("a.gz"))
        self.assertEqual((self.dir / "raw" / "a.gz").read_bytes(), body)
        self.assertEqual(loose, 1)
        self.assertIn(f'NOT PINNED: sha256 = "{sha}"', said)
        self.assertEqual(self.get(self.source("a.gz", sha))[0], 0)
        self.refused(lambda: self.get(self.source("a.gz", "0" * 64)), "has SHA-256", "expected")

    def test_missing_page(self):
        self.refused(lambda: self.get(self.source("none.gz")), "HTTP 404", "its page: p")

    def test_manual_is_not_downloaded(self):  # road-NY, road-USA
        src = {**self.source("a.gz"), "manual": True}
        self.refused(lambda: self.get(src), "no longer served", "its page was: p")
        (self.dir / "raw" / "a.gz").write_bytes(b"x")
        self.assertIn("NOT PINNED", self.get(src)[1])

    def test_archive_to_validation(self):
        """A Graphalytics archive, from download to LDBC's rules."""
        g = self.dir / "g"
        fixture.write_graphalytics(g, "g", self.nodes, self.edges, root=1)
        if not pack(g, self.web / "g.tar.zst"):
            self.skipTest("neither Python 3.14 nor the zstd program is here")
        self.get(self.source("g.tar.zst"))
        raw, spec = self.dir / "raw", {"format": "graphalytics", "files": ["g.tar.zst"]}
        with contextlib.redirect_stdout(io.StringIO()):
            out, _ = self.convert(prep.source_for("g", spec, raw))
        got = {r["algorithm"]: r["status"] for r in validate.validate(URSA, raw / "unpacked", out)}
        self.assertEqual(got, dict.fromkeys(validate.RULES, "pass"))


class Spec(unittest.TestCase):
    def test_usecase_toml(self):
        spec = fetch.load()
        for name, about in spec["sizes"].items():
            with self.subTest(size=name):
                files = [s["file"] for s in spec["sources"] if s["size"] == name]
                here = about["format"] in ("csv", "graphalytics-here")
                self.assertEqual(files, [] if here else about["files"])
                queries = {q.stem for q in (HERE / "queries").glob("*.sql")}
                self.assertLessEqual(set(about.get("skip", [])), queries)


if __name__ == "__main__":
    unittest.main()
