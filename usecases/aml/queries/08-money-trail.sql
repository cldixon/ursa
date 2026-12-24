-- Question: starting from the known laundering transfers, how far can the money
-- have gone, and how much smaller is that than what the graph alone suggests?
-- on_paper: accounts reachable from the payees of those transfers, whatever the
-- dates. in_time: accounts reachable when each transfer must come later than
-- the last and within 72 hours of it. per_seed => false searches from the
-- whole set at once; the starting accounts themselves are not counted.
WITH bad AS (SELECT tx, dst FROM transfers WHERE laundering = 1),
on_paper AS (
  SELECT id, distance FROM hop(ledger, seeds => (SELECT DISTINCT dst FROM bad),
                               steps => 5, per_seed => false)
), in_time AS (
  SELECT t.dst AS id, min(h.distance) AS distance
  FROM hop(money, seeds => (SELECT tx FROM bad), steps => 5, per_seed => false) h
  JOIN transfers t ON t.tx = h.id
  WHERE t.dst NOT IN (SELECT dst FROM bad)
  GROUP BY t.dst
), steps AS (SELECT DISTINCT distance FROM on_paper)
SELECT s.distance AS step,
       (SELECT count(*) FROM on_paper p WHERE p.distance = s.distance) AS on_paper,
       (SELECT count(*) FROM in_time i WHERE i.distance = s.distance) AS in_time
FROM steps s ORDER BY step;
