-- IC4: which topics did this person's friends start posting about in a given month, never having used them before?
SELECT name, count(*) AS posts
FROM GRAPH_TABLE (snb
  MATCH (a:person)-[e1:knows]->(n1:person)<-[e2:has_creator]-(m:message WHERE m.is_post)-[e3:has_tag]->(t:tag)
  COLUMNS (a.id AS start, t.name, m.created))
JOIN params ON start = ic4_person
WHERE created < ic4_end
GROUP BY name, ic4_start
HAVING min(created) >= ic4_start
ORDER BY posts DESC, name LIMIT 10;
