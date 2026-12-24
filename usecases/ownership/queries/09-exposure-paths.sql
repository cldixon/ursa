-- Question: for the exposed entity furthest from its sanctioned party, by which
-- routes is it held?
WITH far AS (
  SELECT near.id, near.seed
  FROM hop(control, seeds => (SELECT id FROM entities WHERE sanctioned),
           steps => 3, direction => 'in', per_seed => false) near
  JOIN entities e ON e.id = near.id
  WHERE NOT e.sanctioned
  ORDER BY near.distance DESC, e.key LIMIT 1)
SELECT p.path, p.step, s.key AS held, d.key AS holder, l.source, l.share_min, l.share_max
FROM k_shortest_paths(control, source => (SELECT id FROM far),
                      target => (SELECT seed FROM far), k => 5) p
JOIN entities s ON s.id = p.src
JOIN entities d ON d.id = p.dst
JOIN holdings l ON l.src = p.src AND l.dst = p.dst
ORDER BY p.path, p.step, l.source;
