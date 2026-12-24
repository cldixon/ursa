-- Question: how many entities are held, within three steps, by a sanctioned
-- party? And how many hold one?
WITH near AS (
  SELECT 'held by a sanctioned party' AS side, id, distance
  FROM hop(control, seeds => (SELECT id FROM entities WHERE sanctioned),
           steps => 3, direction => 'in', per_seed => false)
  UNION ALL
  SELECT 'holds a sanctioned party', id, distance
  FROM hop(control, seeds => (SELECT id FROM entities WHERE sanctioned),
           steps => 3, direction => 'out', per_seed => false))
SELECT near.side, near.distance AS steps, count(*) AS entities
FROM near JOIN entities e ON e.id = near.id
WHERE NOT e.sanctioned
GROUP BY near.side, near.distance
ORDER BY near.side, near.distance;
