-- Question: show me the longer rings, account by account, as an analyst would
-- want to see them.
-- One pattern covers every length: in the money graph each node is a transfer
-- and every step is later than the last. A path that ends by paying the account
-- that made its first transfer is a ring. The last filter keeps rings that pass
-- through each account once.
-- The pattern cannot stop a path once its 72 hours are up, so on a large ledger
-- the search visits many paths it then drops: the limit on them is raised.
SET ursa.max_paths = 200000000;
WITH rings AS (
  SELECT * FROM GRAPH_TABLE (money
    MATCH p = (first)-[s]->{3,5}(last)
    WHERE last.dst = first.src AND last.ts <= first.ts + INTERVAL '72' HOUR
    COLUMNS (first.tx AS ring, vertices(p) AS txs, first.ts AS started,
             date_part('epoch', last.ts - first.ts) / 3600 AS hours,
             first.paid AS sent, last.received AS came_back))
), steps AS (
  SELECT array_to_string(txs, '-') AS path, unnest(txs) AS tx FROM rings
), routes AS (
  SELECT s.path, count(DISTINCT t.src) AS accounts,
         string_agg(a.account, ' > ' ORDER BY t.ts) AS route, min(t.laundering) AS laundering
  FROM steps s JOIN transfers t ON t.tx = s.tx JOIN accounts a ON a.id = t.src
  GROUP BY s.path
)
SELECT o.accounts, r.started, round(r.hours, 1) AS hours, r.sent, r.came_back, o.route, o.laundering
FROM rings r JOIN routes o ON o.path = array_to_string(r.txs, '-')
WHERE o.accounts = cardinality(r.txs)
ORDER BY o.accounts DESC, r.started, o.path
LIMIT 20;
