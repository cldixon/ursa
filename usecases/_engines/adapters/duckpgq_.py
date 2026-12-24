"""DuckPGQ: SQL/PGQ patterns and a few graph functions, as a DuckDB extension.

It is downloaded from DuckDB's community extension host once per run. Where that
host cannot be reached, or has no build for the pinned DuckDB, every cell is
``unsupported`` and carries DuckDB's own error.
"""

from __future__ import annotations

from pins import PINS

from . import Graph, Unsupported
from .duckdb_ import answer as _answer
from .duckdb_ import connect, tables

SQL = {
    "pagerank": "SELECT id, pagerank AS value FROM pagerank(g, n, e)",
    "wcc": "SELECT id, componentId AS value FROM weakly_connected_component(g, n, e)",
    "triangle_count": """
SELECT 0 AS id, count(*) / 6 AS value FROM GRAPH_TABLE (t
  MATCH (a:n)-[x:u]->(b:n)-[y:u]->(c:n)-[z:u]->(a:n) COLUMNS (a.id AS a)) q""",
    "bfs": """
SELECT id, hops AS value FROM GRAPH_TABLE (g
  MATCH p = ANY SHORTEST (a:n WHERE a.id = {source})-[k:e]->*(b:n)
  COLUMNS (b.id AS id, path_length(p) AS hops)) q""",
    "reach": """
SELECT id, 1 AS value FROM GRAPH_TABLE (g
  MATCH p = ANY SHORTEST (a:n WHERE a.id = {source})-[k:e]->*(b:n)
  COLUMNS (b.id AS id)) q
WHERE id <> {source}""",
    "chains": """
SELECT id, count(*) AS value FROM GRAPH_TABLE (g
  MATCH (a:n)-[x:e]->(b:n)-[y:e]->(c:n) COLUMNS (a.id AS id)) q
GROUP BY id""",
}
GRAPH = """
CREATE PROPERTY GRAPH g VERTEX TABLES (n) EDGE TABLES (
  e SOURCE KEY (src) REFERENCES n (id) DESTINATION KEY (dst) REFERENCES n (id))"""
UNDIRECTED_GRAPH = GRAPH.replace("GRAPH g", "GRAPH t").replace("  e SOURCE", "  u SOURCE")
ALGOS = set(SQL)
WHY = {
    "degree": "plain SQL, not a graph query: see duckdb",
    "triangles": "a local clustering coefficient, but no count per node",
}

_con = None


def install() -> None:
    """Download the extension, unless DuckDB already has it. ``engines.py`` does
    this once per run, so a blocked host is asked once, not once per cell."""
    import duckdb

    try:
        connect().execute(f"INSTALL duckpgq FROM {PINS['duckpgq']['repository']}")
    except duckdb.Error as e:
        raise Unsupported(f"DuckPGQ did not install: {' '.join(str(e).split())}") from e


def preload() -> None:
    """Load the extension, outside the clock."""
    global _con
    import duckdb

    _con = connect()
    try:
        _con.execute("LOAD duckpgq")
    except duckdb.Error as e:
        raise Unsupported(f"DuckPGQ did not load: {' '.join(str(e).split())}") from e


def version() -> str:
    import duckdb

    row = _con.execute(
        "SELECT extension_version FROM duckdb_extensions() WHERE extension_name = 'duckpgq'"
    ).fetchone()
    return f"{row[0] if row else 'unknown'} (duckdb {duckdb.__version__})"


def ingest(graph: Graph, algo: str):
    tables(_con, graph)
    if algo == "triangle_count":
        _con.execute("CREATE TABLE u AS SELECT src, dst FROM e UNION SELECT dst, src FROM e")
        _con.execute(UNDIRECTED_GRAPH)
    else:
        _con.execute(GRAPH)
    return _con


def kernel(con, graph: Graph, algo: str):
    sql = SQL[algo]
    if "{source}" in sql:
        sql = sql.replace("{source}", str(graph.source_id))
    return _answer(con, sql)
