-- Question: which entities does every one of those routes pass through?
WITH far AS (
  SELECT near.id, near.seed
  FROM hop(control, seeds => (SELECT id FROM entities WHERE sanctioned),
           steps => 3, direction => 'in', per_seed => false) near
  JOIN entities e ON e.id = near.id
  WHERE NOT e.sanctioned
  ORDER BY near.distance DESC, e.key LIMIT 1)
SELECT e.key AS entity
FROM min_node_cut(control, source => (SELECT id FROM far),
                  target => (SELECT seed FROM far)) c
JOIN entities e ON e.id = c.id
ORDER BY e.key;
