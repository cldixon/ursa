-- Question: which groups does GLEIF show as separate that the other sources join?
WITH together AS (
  SELECT c.id, c.connected_components AS joined, g.connected_components AS alone
  FROM connected_components(control) c
  JOIN connected_components(gleif) g ON g.id = c.id)
SELECT e.key AS first_entity, h.gleif_groups, h.lei_entities
FROM (SELECT joined, min(id) AS id, count(DISTINCT alone) AS gleif_groups,
             count(*) AS lei_entities
      FROM together GROUP BY joined HAVING count(DISTINCT alone) > 1) h
JOIN entities e ON e.id = h.id
ORDER BY h.gleif_groups DESC, h.lei_entities DESC, e.key
LIMIT 20;
