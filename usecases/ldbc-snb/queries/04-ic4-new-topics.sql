-- IC4: which topics did this person's friends start posting about in a given month, never having used them before?
WITH friends AS (
  SELECT id FROM GRAPH_TABLE (snb MATCH (a:person)-[:knows]->(b:person) COLUMNS (a.id AS start, b.id))
  JOIN params ON start = ic4_person
)
SELECT name, count(*) AS posts
FROM friends JOIN GRAPH_TABLE (snb
  MATCH (b:person)<-[:has_creator]-(m:message WHERE m.is_post)-[:has_tag]->(t:tag)
  COLUMNS (b.id, t.name, m.created)) USING (id)
CROSS JOIN params
WHERE created < ic4_end
GROUP BY name, ic4_start
HAVING min(created) >= ic4_start
ORDER BY posts DESC, name LIMIT 10;
