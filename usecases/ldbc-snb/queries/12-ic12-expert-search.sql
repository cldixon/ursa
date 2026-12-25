-- IC12: which friends reply most to posts about a kind of topic, sub-kinds included, and which topics were they?
WITH kinds AS (
  SELECT * FROM GRAPH_TABLE (snb
    MATCH ANY SHORTEST (c:tagclass)-[:subclass_of]->*(top:tagclass)
    COLUMNS (c.id AS class_id, top.name AS top))
  JOIN params ON top = ic12_tag_class
), friends AS (
  SELECT id FROM GRAPH_TABLE (snb MATCH (a:person)-[:knows]->(b:person) COLUMNS (a.id AS start, b.id))
  JOIN params ON start = ic12_person
), replies AS (
  SELECT * FROM friends JOIN GRAPH_TABLE (snb
    MATCH (b:person)<-[:has_creator]-(c:message) COLUMNS (b.id, b.first_name, b.last_name, c.id AS comment_id)) USING (id)
), topics AS (
  SELECT * FROM GRAPH_TABLE (snb
    MATCH (c:message)-[:reply_of]->(m:message WHERE m.is_post)-[:has_tag]->(t:tag)
    COLUMNS (c.id AS comment_id, t.name AS tag, t.class_id))
)
SELECT id, first_name, last_name, string_agg(DISTINCT tag, ';' ORDER BY tag) AS tags, count(DISTINCT comment_id) AS replies
FROM replies JOIN topics USING (comment_id)
WHERE class_id IN (SELECT class_id FROM kinds)
GROUP BY id, first_name, last_name
ORDER BY replies DESC, id LIMIT 20;
