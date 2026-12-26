"""python3 -m unittest benchmarks/board/test_build.py"""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import build

TASKS = [{"id": "pagerank"}, {"id": "pattern"}]
TOOLS = [{"id": "ursa"}, {"id": "igraph"}, {"id": "networkx"}]
GRAPH = {"id": "g", "kind": "Test", "what": "a graph", "report": "r.md"}
REPORT = """## g

| Algorithm | Threads | ursa | igraph |
|---|---:|---:|---:|
| pagerank | 4 | 0.5 (1.5) | {time} |

- Graph: 10 nodes, 1,200 stored edges (undirected, each edge both ways)

| Algorithm | igraph |
|---|---|
| pagerank | {check} |
"""


class Speed(unittest.TestCase):
    def graph(self, time="2.0 (3.0)", check="pass: exact", tasks=TASKS, tools=TOOLS):
        return build.speed(GRAPH, tasks, tools, REPORT.format(time=time, check=check))

    def test_both_clocks(self):
        r = self.graph()["rows"]["pagerank"]
        self.assertEqual(r["ursa"], {"status": "ok", "loaded": 0.5, "files": 1.5})
        self.assertEqual(r["igraph"], {"status": "ok", "loaded": 2.0, "files": 3.0})
        only = self.graph(time="2.0")["rows"]["pagerank"]["igraph"]
        self.assertEqual(only, {"status": "ok", "loaded": 2.0})

    def test_an_undirected_edge_counts_once(self):
        self.assertEqual(self.graph()["edges"], 600)

    def test_what_has_no_time_says_why(self):
        r = self.graph(time="unsupported", check="unsupported")["rows"]
        self.assertEqual(r["pagerank"]["igraph"], {"status": "unsupported"})
        self.assertEqual(r["pagerank"]["networkx"], {"status": "not run"})
        self.assertEqual(r["pattern"]["ursa"], {"status": "not run"})
        r = self.graph(check="FAIL: 3 rows differ")["rows"]
        self.assertEqual(r["pagerank"]["igraph"], {"status": "disagreed"})

    def test_no_result_is_left_out_quietly(self):
        with self.assertRaises(build.BoardError):
            self.graph(tasks=TASKS[1:])
        with self.assertRaises(build.BoardError):
            self.graph(tools=TOOLS[:1])

    def test_refuses_a_cell_it_cannot_read(self):
        with self.assertRaises(build.BoardError):
            self.graph(time="soon")


class Coverage(unittest.TestCase):
    def test_refuses_a_function_ursa_does_not_have(self):
        with self.assertRaises(build.BoardError):
            build.coverage([{"name": "x", "ursa": "nope"}], TOOLS, "### pagerank\n")


if __name__ == "__main__":
    unittest.main()
