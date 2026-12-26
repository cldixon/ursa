"""python3 -m unittest benchmarks/board/test_build.py"""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import build

TASKS = [{"id": "pagerank"}, {"id": "pattern"}]
TOOLS = [{"id": "ursa"}, {"id": "igraph"}, {"id": "networkx"}]
GRAPH = {"id": "g", "name": "G", "report": "r.md"}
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
        r = self.graph(time="timeout", check="timeout")["rows"]
        self.assertEqual(r["pagerank"]["igraph"], {"status": "timeout"})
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


class Patterns(unittest.TestCase):
    TEXT = """- Runs of each cell on each clock: 3, each a new process

| Question | ursa | duckdb | duckpgq | checked against Ursa |
|---|---:|---:|---:|---|
| q1 | 0.2 (0.3) / 0.1 | 0.1 (0.4) / 0.1 | 0.1 (5.0) / 0.2 | duckdb pass ; duckpgq fail |
| q2 | 0.2 (0.3) / 0.1 | - | - | |
"""

    def test_both_clocks_and_only_what_compares(self):
        spec = {"report": "r.md", "tools": ["duckdb", "duckpgq", "ursa"]}
        found = build.patterns(spec, self.TEXT)["queries"]
        self.assertEqual(list(found), ["q1"])
        self.assertEqual(found["q1"]["duckdb"], {"status": "ok", "loaded": 0.1, "files": 0.4})
        self.assertEqual(found["q1"]["duckpgq"], {"status": "disagreed"})

    def test_runs_are_read_and_required(self):
        self.assertEqual(build.runs_of("r.md", self.TEXT), 3)
        with self.assertRaises(build.BoardError):
            build.runs_of("r.md", REPORT)

    def test_the_limits_are_read_and_required(self):
        self.assertEqual(build.limits_of("r.md", "- Limits per run: 600 s, 13 GB\n"), (600, 13))
        with self.assertRaises(build.BoardError):
            build.limits_of("r.md", REPORT)


class Coverage(unittest.TestCase):
    def test_refuses_a_function_ursa_does_not_have(self):
        with self.assertRaises(build.BoardError):
            build.coverage([{"name": "x", "ursa": "nope"}], TOOLS, "### pagerank\n")


if __name__ == "__main__":
    unittest.main()
