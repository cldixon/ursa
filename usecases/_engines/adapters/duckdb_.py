"""DuckDB with nothing but SQL: the "you already have DuckDB" baseline.

Joins and recursive CTEs. ``USING KEY`` keeps one row per node in the recursion,
where a plain CTE would keep one per path. PageRank, strong components, Louvain
and betweenness have no reasonable SQL and are left out.
"""

from __future__ import annotations

from . import Graph, threads

_WHY = "no built-in, and no reasonable SQL for it"
WHY = {a: _WHY for a in ("pagerank", "scc", "louvain", "betweenness")}

# Tables: n(id), e(src, dst[, weight]). `u` is each undirected edge once and
# pointed from its end of lower degree, which keeps the triangle join small;
# `b` is every edge both ways; `h` is the acyclic edges.
VIEWS = {
    "wcc": "CREATE TABLE b AS SELECT src, dst FROM e UNION SELECT dst, src FROM e",
    "triangles": """
CREATE TABLE u AS
WITH p AS (SELECT DISTINCT least(src, dst) AS a, greatest(src, dst) AS b FROM e),
     k AS (SELECT id, count(*) AS k
           FROM (SELECT a AS id FROM p UNION ALL SELECT b FROM p) GROUP BY id)
SELECT CASE WHEN (ka.k, a) < (kb.k, b) THEN a ELSE b END AS src,
       CASE WHEN (ka.k, a) < (kb.k, b) THEN b ELSE a END AS dst
FROM p JOIN k ka ON ka.id = a JOIN k kb ON kb.id = b""",
    "hierarchy": "CREATE TABLE h AS SELECT src, dst FROM e WHERE {hierarchy}",
}
VIEWS["triangle_count"] = VIEWS["triangles"]

_TRI = """
FROM u x JOIN u y ON y.src = x.dst JOIN u z ON z.src = x.src AND z.dst = y.dst"""

SQL = {
    "degree": """
SELECT n.id, count(e.src) AS value FROM n LEFT JOIN e ON e.src = n.id GROUP BY n.id""",
    # The smallest id spreads along edges until no node can improve.
    "wcc": """
WITH RECURSIVE cc(id, comp) USING KEY (id) AS (
  SELECT id, id FROM n
  UNION
  SELECT b.dst, min(cc.comp) FROM cc JOIN b ON b.src = cc.id
  JOIN recurring.cc AS seen ON seen.id = b.dst
  WHERE cc.comp < seen.comp GROUP BY b.dst)
SELECT id, comp AS value FROM cc""",
    "triangles": f"""
WITH t AS (SELECT x.src AS a, x.dst AS b, y.dst AS c {_TRI})
SELECT n.id, count(v.id) AS value FROM n LEFT JOIN (
  SELECT a AS id FROM t UNION ALL SELECT b FROM t UNION ALL SELECT c FROM t) v ON v.id = n.id
GROUP BY n.id""",
    "triangle_count": f"SELECT 0 AS id, count(*) AS value {_TRI}",
    "bfs": """
WITH RECURSIVE r(id, hop) USING KEY (id) AS (
  SELECT {source}::BIGINT, 0
  UNION
  SELECT e.dst, min(r.hop) + 1 FROM r JOIN e ON e.src = r.id
  LEFT JOIN recurring.r AS seen ON seen.id = e.dst
  WHERE seen.id IS NULL GROUP BY e.dst)
SELECT id, hop AS value FROM r""",
    # UNION, not UNION ALL: a node already found is not followed again.
    "reach": """
WITH RECURSIVE r(id) AS (
  SELECT dst FROM e WHERE src = {source}
  UNION
  SELECT e.dst FROM r JOIN e ON e.src = r.id)
SELECT id, 1 AS value FROM r WHERE id <> {source}""",
    "sssp": """
WITH RECURSIVE r(id, d) USING KEY (id) AS (
  SELECT {source}::BIGINT, 0::DOUBLE
  UNION
  SELECT e.dst, min(r.d + e.weight) FROM r JOIN e ON e.src = r.id
  LEFT JOIN recurring.r AS seen ON seen.id = e.dst
  WHERE seen.id IS NULL OR r.d + e.weight < seen.d GROUP BY e.dst)
SELECT id, d AS value FROM r""",
    "chains": """
SELECT x.src AS id, count(*) AS value FROM e x JOIN e y ON y.src = x.dst GROUP BY x.src""",
    # A node's layer is the longest chain above it. Does not end on a cycle.
    "hierarchy": """
WITH RECURSIVE r(id, layer) USING KEY (id) AS (
  SELECT id, 0 FROM n
  UNION
  SELECT h.dst, max(r.layer) + 1 FROM r JOIN h ON h.src = r.id
  JOIN recurring.r AS seen ON seen.id = h.dst
  WHERE r.layer + 1 > seen.layer GROUP BY h.dst)
SELECT id, layer AS value FROM r""",
}
ALGOS = set(SQL)


def preload() -> None:
    import duckdb  # noqa: F401


def version() -> str:
    import duckdb

    return duckdb.__version__


def connect():
    import duckdb

    return duckdb.connect(config={"threads": threads()})


def tables(con, graph: Graph) -> None:
    p = graph.path.as_posix()
    con.execute(f"CREATE TABLE e AS FROM '{p}/edges.parquet'")
    con.execute(f"CREATE TABLE n AS FROM '{p}/nodes.parquet'")


def ingest(graph: Graph, algo: str):
    con = connect()
    tables(con, graph)
    if algo in VIEWS:
        keep = "true" if graph.meta.get("hierarchy") == "all" else "src < dst"
        con.execute(VIEWS[algo].replace("{hierarchy}", keep))
    return con


def answer(con, sql: str):
    r = con.execute(sql).fetchnumpy()
    return r["id"], r["value"]


def kernel(con, graph: Graph, algo: str):
    sql = SQL[algo]
    if "{source}" in sql:
        sql = sql.replace("{source}", str(graph.source_id))
    return answer(con, sql)
