-- IC6: which tags appear next to a given tag on posts by friends and friends of friends?
WITH circle AS (
  SELECT id FROM GRAPH_TABLE (snb
    MATCH ANY SHORTEST (a:person WHERE a.id IN (SELECT ic6_person FROM params))-[e1:knows]->{1,2}(b:person)
    COLUMNS (a.id AS start, b.id)) CROSS JOIN params
  WHERE id <> start
)
SELECT name, count(*) AS posts
FROM circle JOIN GRAPH_TABLE (snb
  MATCH (given:tag)<-[e1:has_tag]-(m:message WHERE m.is_post)-[e2:has_tag]->(t:tag), (m:message)-[e3:has_creator]->(b:person)
  COLUMNS (b.id, given.name AS given, t.name)) USING (id)
JOIN params ON given = ic6_tag
WHERE name <> given
GROUP BY name
ORDER BY posts DESC, name LIMIT 10;
