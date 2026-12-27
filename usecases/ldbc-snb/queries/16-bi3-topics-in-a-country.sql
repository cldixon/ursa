-- BI3: which forums run by someone in a given country have the most messages on a kind of topic?
WITH thread AS (
  SELECT * FROM GRAPH_TABLE (snb
    MATCH ANY SHORTEST (m:message)-[:reply_of]->*(root:message WHERE root.is_post)
    COLUMNS (m.id AS message_id, root.id AS root_id))
), on_topic AS (
  SELECT DISTINCT message_id FROM GRAPH_TABLE (snb
    MATCH (m:message)-[:has_tag]->(:tag)-[:has_type]->(k:tagclass)
    COLUMNS (m.id AS message_id, k.name AS kind))
  JOIN params ON kind = bi3_tag_class
)
SELECT id, title, created, moderator_id, count(*) AS messages
FROM on_topic JOIN thread USING (message_id) JOIN GRAPH_TABLE (snb
  MATCH (root:message)-[:posted_in]->(f:forum)-[:has_moderator]->(:person)-[:lives_in]->(:place)-[:part_of]->(c:place)
  COLUMNS (root.id AS root_id, f.id, f.title, f.created, f.moderator_id, c.name AS country)) USING (root_id)
JOIN params ON country = bi3_country
GROUP BY id, title, created, moderator_id
ORDER BY messages DESC, id LIMIT 20;
