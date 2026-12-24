-- Question: which entities are held by a sanctioned party, and which party is
-- nearest?
WITH near AS (
  SELECT id, seed, distance
  FROM hop(control, seeds => (SELECT id FROM entities WHERE sanctioned),
           steps => 3, direction => 'in', per_seed => false))
SELECT e.key AS entity, s.key AS sanctioned_party, near.distance AS steps
FROM near
JOIN entities e ON e.id = near.id
JOIN entities s ON s.id = near.seed
WHERE NOT e.sanctioned
ORDER BY near.distance, e.key
LIMIT 20;
