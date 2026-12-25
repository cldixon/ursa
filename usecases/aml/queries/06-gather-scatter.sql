-- Question: which accounts collect from four or more others within 24 hours and
-- then pay out to four or more within the next 24, and how often is that
-- laundering?
-- Each incoming transfer (pivot) splits the clock at a hub: payers are counted
-- in the 24 hours up to it, payees in the 24 hours after it. Two small patterns
-- that share the pivot do this without pairing every payer with every payee.
-- right: four or more payers and four or more payees belong to one attempt.
WITH ins AS (
  SELECT * FROM GRAPH_TABLE (ledger
    MATCH (x)-[pivot]->(hub)<-[i]-(payer)
    WHERE i.ts <= pivot.ts AND i.ts > pivot.ts - INTERVAL '24' HOUR
    COLUMNS (hub.id AS hub, pivot.tx AS pivot, payer.id AS other, i.tx AS tx))
), outs AS (
  SELECT * FROM GRAPH_TABLE (ledger
    MATCH (x)-[pivot]->(hub)-[o]->(payee)
    WHERE o.ts > pivot.ts AND o.ts <= pivot.ts + INTERVAL '24' HOUR
    COLUMNS (hub.id AS hub, pivot.tx AS pivot, payee.id AS other, o.tx AS tx))
), hits AS (
  SELECT i.hub, i.pivot, array_concat(i.txs, o.txs) AS txs
  FROM (SELECT hub, pivot, array_agg(tx) AS txs FROM ins
        GROUP BY hub, pivot HAVING count(DISTINCT other) >= 4) i
  JOIN (SELECT pivot, array_agg(tx) AS txs FROM outs
        GROUP BY pivot HAVING count(DISTINCT other) >= 4) o ON o.pivot = i.pivot
), steps AS (
  SELECT hub, pivot, unnest(txs) AS tx FROM hits
), judged AS (
  SELECT s.hub, t.attempt, t.pattern,
         t.attempt IS NOT NULL
           AND count(DISTINCT e.src) FILTER (WHERE e.dst = s.hub) >= 4
           AND count(DISTINCT e.dst) FILTER (WHERE e.src = s.hub) >= 4 AS is_right
  FROM steps s JOIN transfers e ON e.tx = s.tx LEFT JOIN truth t ON t.tx = s.tx AND t.decoy = 0
  GROUP BY s.hub, s.pivot, t.attempt, t.pattern
), found AS (
  SELECT count(DISTINCT hub) AS found, count(DISTINCT hub) FILTER (WHERE is_right) AS is_right,
         count(DISTINCT attempt) FILTER (WHERE is_right AND pattern = 'GATHER-SCATTER') AS caught
  FROM judged
), flags AS (
  SELECT count(*) AS flagged, sum(laundering) AS laundering
  FROM transfers WHERE tx IN (SELECT tx FROM steps)
), planted AS (
  SELECT count(DISTINCT attempt) AS planted FROM truth
  WHERE pattern = 'GATHER-SCATTER' AND decoy = 0
)
SELECT found, is_right AS "right", planted, caught,
       round(1.0 * is_right / nullif(found, 0), 3) AS "precision",
       round(1.0 * caught / nullif(planted, 0), 3) AS recall, flagged, laundering
FROM found CROSS JOIN flags CROSS JOIN planted;
