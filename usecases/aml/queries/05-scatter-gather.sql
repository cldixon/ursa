-- Question: which accounts pay four or more others that all then pay the same
-- collector, within 72 hours, and how often is that laundering?
-- legs: the money that went from a payer through one account to a collector, in
-- that order. A pair is found when, counting from some leg's first transfer,
-- four or more different middle accounts finish within 72 hours.
-- right: four or more of the middle accounts belong to one labelled attempt.
WITH legs AS (
  SELECT * FROM GRAPH_TABLE (ledger
    MATCH (payer)-[e1]->(middle)-[e2]->(collector)
    WHERE e1.ts < e2.ts AND e2.ts <= e1.ts + INTERVAL '72' HOUR
      AND ALL_DIFFERENT(payer, middle, collector)
    COLUMNS (payer.id AS payer, middle.id AS middle, collector.id AS collector,
             e1.tx AS tx1, e2.tx AS tx2, e1.ts AS t1, e2.ts AS t2))
), windows AS (
  SELECT f.payer, f.collector, f.t1 AS started
  FROM legs f JOIN legs l ON l.payer = f.payer AND l.collector = f.collector
   AND l.t1 >= f.t1 AND l.t2 <= f.t1 + INTERVAL '72' HOUR
  GROUP BY f.payer, f.collector, f.t1
  HAVING count(DISTINCT l.middle) >= 4
), hits AS (
  SELECT DISTINCT l.* FROM windows w JOIN legs l ON l.payer = w.payer AND l.collector = w.collector
   AND l.t1 >= w.started AND l.t2 <= w.started + INTERVAL '72' HOUR
), judged AS (
  SELECT concat(h.payer, '>', h.collector) AS pair, y.attempt, y.pattern,
         y.attempt IS NOT NULL AND count(DISTINCT h.middle) >= 4 AS is_right
  FROM hits h LEFT JOIN truth x ON x.tx = h.tx1 AND x.decoy = 0
              LEFT JOIN truth y ON y.tx = h.tx2 AND y.attempt = x.attempt
  GROUP BY h.payer, h.collector, y.attempt, y.pattern
), found AS (
  SELECT count(DISTINCT pair) AS found, count(DISTINCT pair) FILTER (WHERE is_right) AS is_right,
         count(DISTINCT attempt) FILTER (WHERE is_right AND pattern = 'SCATTER-GATHER') AS caught
  FROM judged
), flags AS (
  SELECT count(*) AS flagged, sum(laundering) AS laundering
  FROM transfers WHERE tx IN (SELECT unnest([tx1, tx2]) FROM hits)
), planted AS (
  SELECT count(DISTINCT attempt) AS planted FROM truth
  WHERE pattern = 'SCATTER-GATHER' AND decoy = 0
)
SELECT found, is_right AS "right", planted, caught,
       round(1.0 * is_right / nullif(found, 0), 3) AS "precision",
       round(1.0 * caught / nullif(planted, 0), 3) AS recall, flagged, laundering
FROM found CROSS JOIN flags CROSS JOIN planted;
