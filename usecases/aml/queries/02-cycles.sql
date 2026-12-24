-- Question: where does money go round in a ring of 2 to 6 accounts, each
-- transfer later than the last, all within 72 hours, and how often is that
-- laundering?
-- One pattern per length, as each transfer needs a name to compare its time.
-- The 72 hours are written on every transfer, not only the last: the answer is
-- the same, and Ursa can then drop a path as soon as it runs out of time.
-- found: rings that fit. right: every transfer of the ring belongs to one
-- labelled attempt. planted: labelled cycles of that length (any, so a length
-- past 6 is a row with none found); caught: how many
-- of them were found. flagged: transfers on a ring; laundering: those of them
-- labelled so. precision = right / found, recall = caught / planted.
WITH rings AS (
  SELECT 2 AS size, txs FROM GRAPH_TABLE (ledger
    MATCH (a)-[e1]->(b)-[e2]->(a)
    WHERE e1.ts < e2.ts AND e2.ts <= e1.ts + INTERVAL '72' HOUR
      AND ALL_DIFFERENT(a, b)
    COLUMNS ([e1.tx, e2.tx] AS txs))
  UNION ALL
  SELECT 3 AS size, txs FROM GRAPH_TABLE (ledger
    MATCH (a)-[e1]->(b)-[e2]->(c)-[e3]->(a)
    WHERE e1.ts < e2.ts AND e2.ts <= e1.ts + INTERVAL '72' HOUR
      AND e2.ts < e3.ts AND e3.ts <= e1.ts + INTERVAL '72' HOUR
      AND ALL_DIFFERENT(a, b, c)
    COLUMNS ([e1.tx, e2.tx, e3.tx] AS txs))
  UNION ALL
  SELECT 4 AS size, txs FROM GRAPH_TABLE (ledger
    MATCH (a)-[e1]->(b)-[e2]->(c)-[e3]->(d)-[e4]->(a)
    WHERE e1.ts < e2.ts AND e2.ts <= e1.ts + INTERVAL '72' HOUR
      AND e2.ts < e3.ts AND e3.ts <= e1.ts + INTERVAL '72' HOUR
      AND e3.ts < e4.ts AND e4.ts <= e1.ts + INTERVAL '72' HOUR
      AND ALL_DIFFERENT(a, b, c, d)
    COLUMNS ([e1.tx, e2.tx, e3.tx, e4.tx] AS txs))
  UNION ALL
  SELECT 5 AS size, txs FROM GRAPH_TABLE (ledger
    MATCH (a)-[e1]->(b)-[e2]->(c)-[e3]->(d)-[e4]->(e)-[e5]->(a)
    WHERE e1.ts < e2.ts AND e2.ts <= e1.ts + INTERVAL '72' HOUR
      AND e2.ts < e3.ts AND e3.ts <= e1.ts + INTERVAL '72' HOUR
      AND e3.ts < e4.ts AND e4.ts <= e1.ts + INTERVAL '72' HOUR
      AND e4.ts < e5.ts AND e5.ts <= e1.ts + INTERVAL '72' HOUR
      AND ALL_DIFFERENT(a, b, c, d, e)
    COLUMNS ([e1.tx, e2.tx, e3.tx, e4.tx, e5.tx] AS txs))
  UNION ALL
  SELECT 6 AS size, txs FROM GRAPH_TABLE (ledger
    MATCH (a)-[e1]->(b)-[e2]->(c)-[e3]->(d)-[e4]->(e)-[e5]->(f)-[e6]->(a)
    WHERE e1.ts < e2.ts AND e2.ts <= e1.ts + INTERVAL '72' HOUR
      AND e2.ts < e3.ts AND e3.ts <= e1.ts + INTERVAL '72' HOUR
      AND e3.ts < e4.ts AND e4.ts <= e1.ts + INTERVAL '72' HOUR
      AND e4.ts < e5.ts AND e5.ts <= e1.ts + INTERVAL '72' HOUR
      AND e5.ts < e6.ts AND e6.ts <= e1.ts + INTERVAL '72' HOUR
      AND ALL_DIFFERENT(a, b, c, d, e, f)
    COLUMNS ([e1.tx, e2.tx, e3.tx, e4.tx, e5.tx, e6.tx] AS txs))
), numbered AS (
  SELECT size, array_to_string(txs, '-') AS ring, unnest(txs) AS tx FROM rings
), judged AS (
  SELECT n.size, n.ring, n.tx, e.laundering, t.attempt,
         t.pattern = 'CYCLE' AND t.size = n.size AS as_planted,
         count(t.attempt) OVER r = n.size AND min(t.attempt) OVER r = max(t.attempt) OVER r AS is_right
  FROM numbered n JOIN transfers e ON e.tx = n.tx LEFT JOIN truth t ON t.tx = n.tx AND t.decoy = 0
  WINDOW r AS (PARTITION BY n.size, n.ring)
), found AS (
  SELECT size, count(DISTINCT ring) AS found,
         count(DISTINCT ring) FILTER (WHERE is_right) AS is_right,
         count(DISTINCT attempt) FILTER (WHERE is_right AND as_planted) AS caught,
         count(DISTINCT tx) AS flagged,
         count(DISTINCT tx) FILTER (WHERE laundering = 1) AS laundering
  FROM judged GROUP BY size
), planted AS (
  SELECT size, count(DISTINCT attempt) AS planted FROM truth
  WHERE pattern = 'CYCLE' AND decoy = 0 GROUP BY size
)
SELECT coalesce(f.size, p.size) AS size, coalesce(f.found, 0) AS found,
       coalesce(f.is_right, 0) AS "right", coalesce(p.planted, 0) AS planted,
       coalesce(f.caught, 0) AS caught, round(1.0 * f.is_right / f.found, 3) AS "precision",
       round(1.0 * coalesce(f.caught, 0) / p.planted, 3) AS recall,
       coalesce(f.flagged, 0) AS flagged, coalesce(f.laundering, 0) AS laundering
FROM found f FULL JOIN planted p ON p.size = f.size
ORDER BY size;
