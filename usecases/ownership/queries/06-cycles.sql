-- Question: which entities own themselves through others, and by what route?
WITH strong AS (
  SELECT id, connected_components AS loop FROM connected_components(control, mode => 'strong'))
SELECT e.key AS entity, p.hops, array_to_string(p.route, ' > ') AS route_by_id
FROM GRAPH_TABLE (control
  MATCH p = ANY SHORTEST
    (a WHERE a.id IN (SELECT id FROM strong
                      WHERE loop IN (SELECT loop FROM strong GROUP BY loop HAVING count(*) > 1)))
    -[h]->+ (a)
  COLUMNS (a.id AS id, path_length(p) AS hops, vertices(p) AS route)) p
JOIN entities e ON e.id = p.id
ORDER BY p.hops, e.key
LIMIT 20;
