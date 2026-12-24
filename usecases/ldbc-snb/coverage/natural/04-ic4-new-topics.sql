-- IC4: which topics did this person's friends start posting about in a given month, never having used them before?
SELECT name, count(*) AS posts
FROM GRAPH_TABLE (snb
  MATCH (a:person WHERE a.id IN (SELECT ic4_person FROM params))-[:knows]->(:person)
        <-[:has_creator]-(m:message WHERE m.is_post)-[:has_tag]->(t:tag)
  COLUMNS (t.name, m.created)) CROSS JOIN params
WHERE created < ic4_end
GROUP BY name, ic4_start
HAVING min(created) >= ic4_start
ORDER BY posts DESC, name LIMIT 10;
