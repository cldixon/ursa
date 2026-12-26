"""python3 -m unittest benchmarks/board/test_build.py"""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import build

TASKS = [{"id": "pagerank"}, {"id": "pattern"}]
TOOLS = [{"id": "ursa"}, {"id": "igraph"}, {"id": "networkx"}]
GRAPH = {"id": "g", "what": "a graph", "report": "r.md"}
REPORT = """## g (10 nodes, 1,200 stored edges)

| Algorithm | Threads | ursa | igraph |
|---|---:|---:|---:|
| pagerank | 4 | 0.5 (1.5) | {time} |

| Algorithm | igraph |
|---|---|
| pagerank | {check} |
"""


class Speed(unittest.TestCase):
    def rows(self, time="2.0 (3.0)", check="pass: exact"):
        return build.speed(GRAPH, TASKS, TOOLS, REPORT.format(time=time, check=check))["rows"]

    def test_takes_the_time_from_files_to_answer(self):
        r = self.rows()["pagerank"]
        self.assertEqual(r["ursa"], {"status": "ok", "seconds": 1.5})
        self.assertEqual(r["igraph"], {"status": "ok", "seconds": 3.0})

    def test_what_did_not_run_says_so(self):
        r = self.rows(time="unsupported", check="unsupported")
        self.assertEqual(r["pagerank"]["igraph"], {"status": "unsupported"})
        self.assertEqual(r["pagerank"]["networkx"], {"status": "not run"})
        self.assertEqual(r["pattern"]["ursa"], {"status": "not run"})

    def test_refuses_a_wrong_answer_and_a_cell_it_cannot_read(self):
        with self.assertRaises(build.BoardError):
            self.rows(check="FAIL: 3 rows differ")
        with self.assertRaises(build.BoardError):
            self.rows(time="soon")


class Coverage(unittest.TestCase):
    def test_refuses_a_function_ursa_does_not_have(self):
        with self.assertRaises(build.BoardError):
            build.coverage([{"name": "x", "ursa": "nope"}], TOOLS, "### pagerank\n")


if __name__ == "__main__":
    unittest.main()
