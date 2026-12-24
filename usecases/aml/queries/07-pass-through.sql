-- Question: where is money handed on three times or more, each time within two
-- hours and with at least 90% of it intact, and how often is that laundering?
-- The relay graph has an edge for each such hand-over, so a chain of any length
-- is a path. TRAIL allows + with no upper bound: time only runs forward, so
-- every path ends. Only whole chains count: nothing before, nothing after.
-- One row per chain length. right: every transfer belongs to one attempt.
WITH chains AS (
  SELECT row_number() OVER (ORDER BY array_to_string(txs, '-')) AS chain, size, txs
  FROM GRAPH_TABLE (relay MATCH p = TRAIL (first)-[s]->+(last)
                    COLUMNS (path_length(p) + 1 AS size, vertices(p) AS txs,
                             first.tx AS first, last.tx AS last))
  WHERE size >= 3 AND first NOT IN (SELECT later FROM passed_on)
                  AND last NOT IN (SELECT earlier FROM passed_on)
), steps AS (
  SELECT chain, size, unnest(txs) AS tx FROM chains
), judged AS (
  SELECT s.chain, s.size, sum(e.laundering) AS laundering,
         count(t.attempt) = s.size AND count(DISTINCT t.attempt) = 1 AS is_right,
         min(CASE WHEN t.pattern = 'PASS-THROUGH' AND t.size = s.size THEN t.attempt END) AS attempt
  FROM steps s JOIN transfers e ON e.tx = s.tx LEFT JOIN truth t ON t.tx = s.tx AND t.decoy = 0
  GROUP BY s.chain, s.size
), planted AS (
  SELECT size, count(DISTINCT attempt) AS planted FROM truth
  WHERE pattern = 'PASS-THROUGH' AND decoy = 0 GROUP BY size
), found AS (
  SELECT size, count(*) AS found, count(*) FILTER (WHERE is_right) AS is_right,
         count(DISTINCT attempt) FILTER (WHERE is_right) AS caught,
         sum(size) AS flagged, sum(laundering) AS laundering
  FROM judged GROUP BY size
)
SELECT coalesce(f.size, p.size) AS size, coalesce(f.found, 0) AS found,
       coalesce(f.is_right, 0) AS "right", coalesce(p.planted, 0) AS planted,
       coalesce(f.caught, 0) AS caught, round(1.0 * f.is_right / f.found, 3) AS "precision",
       round(1.0 * coalesce(f.caught, 0) / p.planted, 3) AS recall,
       coalesce(f.flagged, 0) AS flagged, coalesce(f.laundering, 0) AS laundering
FROM found f FULL JOIN planted p ON p.size = f.size
ORDER BY size;
