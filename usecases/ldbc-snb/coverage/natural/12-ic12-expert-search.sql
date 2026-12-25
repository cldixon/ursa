-- IC12: which friends reply most to posts about a kind of topic, sub-kinds included, and which topics were they?
WITH kinds AS (
  SELECT * FROM GRAPH_TABLE (snb
    MATCH ANY SHORTEST (c:tagclass)-[:subclass_of]->*(top:tagclass)
    COLUMNS (c.id, top.name AS top))
  WHERE top = (SELECT ic12_tag_class FROM params)
)
SELECT id, first_name, last_name, string_agg(DISTINCT tag, ';' ORDER BY tag) AS tags, count(DISTINCT comment_id) AS replies
FROM GRAPH_TABLE (snb
  MATCH (a:person WHERE a.id IN (SELECT ic12_person FROM params))-[:knows]->(b:person)<-[:has_creator]-(c:message)
        -[:reply_of]->(m:message WHERE m.is_post)-[:has_tag]->(t:tag)
  COLUMNS (b.id, b.first_name, b.last_name, c.id AS comment_id, t.name AS tag, t.class_id))
WHERE class_id IN (SELECT id FROM kinds)
GROUP BY id, first_name, last_name
ORDER BY replies DESC, id LIMIT 20;
