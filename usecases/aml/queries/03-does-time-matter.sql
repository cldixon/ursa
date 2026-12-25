-- Question: how much does the clock matter? Rings of 2 to 5 accounts counted
-- three ways: any times at all, each transfer later than the last, and that
-- within 72 hours.
-- A ring with no time condition matches once from each of its accounts, so the
-- count is divided by its length. In time order only one starting point fits.
WITH matches AS (
  SELECT 2 AS size, in_order, in_order AND quick AS in_window, count(*) AS n FROM GRAPH_TABLE (ledger
    MATCH (a)-[e1]->(b)-[e2]->(a)
    WHERE ALL_DIFFERENT(a, b)
    COLUMNS (e1.ts < e2.ts AS in_order,
             e2.ts <= e1.ts + INTERVAL '72' HOUR AS quick)) GROUP BY ALL
  UNION ALL
  SELECT 3 AS size, in_order, in_order AND quick AS in_window, count(*) AS n FROM GRAPH_TABLE (ledger
    MATCH (a)-[e1]->(b)-[e2]->(c)-[e3]->(a)
    WHERE ALL_DIFFERENT(a, b, c)
    COLUMNS (e1.ts < e2.ts AND e2.ts < e3.ts AS in_order,
             e3.ts <= e1.ts + INTERVAL '72' HOUR AS quick)) GROUP BY ALL
  UNION ALL
  SELECT 4 AS size, in_order, in_order AND quick AS in_window, count(*) AS n FROM GRAPH_TABLE (ledger
    MATCH (a)-[e1]->(b)-[e2]->(c)-[e3]->(d)-[e4]->(a)
    WHERE ALL_DIFFERENT(a, b, c, d)
    COLUMNS (e1.ts < e2.ts AND e2.ts < e3.ts AND e3.ts < e4.ts AS in_order,
             e4.ts <= e1.ts + INTERVAL '72' HOUR AS quick)) GROUP BY ALL
  UNION ALL
  SELECT 5 AS size, in_order, in_order AND quick AS in_window, count(*) AS n FROM GRAPH_TABLE (ledger
    MATCH (a)-[e1]->(b)-[e2]->(c)-[e3]->(d)-[e4]->(e)-[e5]->(a)
    WHERE ALL_DIFFERENT(a, b, c, d, e)
    COLUMNS (e1.ts < e2.ts AND e2.ts < e3.ts AND e3.ts < e4.ts AND e4.ts < e5.ts AS in_order,
             e5.ts <= e1.ts + INTERVAL '72' HOUR AS quick)) GROUP BY ALL
)
SELECT size, sum(n) / size AS any_time,
       coalesce(sum(n) FILTER (WHERE in_order), 0) AS in_order,
       coalesce(sum(n) FILTER (WHERE in_window), 0) AS within_72h
FROM matches GROUP BY size ORDER BY size;
