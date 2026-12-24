-- IC6: which tags appear next to a given tag on posts by friends and friends of friends?
SELECT name, count(*) AS posts
FROM GRAPH_TABLE (snb
  MATCH ANY SHORTEST (a:person WHERE a.id IN (SELECT ic6_person FROM params))-[:knows]->{1,2}(b:person),
        (b)<-[:has_creator]-(m:message WHERE m.is_post),
        (given:tag)<-[:has_tag]-(m)-[:has_tag]->(t:tag)
  COLUMNS (a.id AS start, b.id, given.name AS given, t.name))
WHERE id <> start AND given = (SELECT ic6_tag FROM params) AND name <> given
GROUP BY name
ORDER BY posts DESC, name LIMIT 10;
