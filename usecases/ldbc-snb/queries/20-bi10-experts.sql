-- BI10: which people three or four steps away, in a given country, write about a kind of topic, and with which tags?
WITH far AS (
  SELECT id FROM GRAPH_TABLE (snb
    MATCH p = ANY SHORTEST (a:person WHERE a.id IN (SELECT bi10_person FROM params))-[:knows]->{1,4}(b:person)
    COLUMNS (a.id AS start, b.id, path_length(p) AS distance)) CROSS JOIN params
  WHERE distance >= 3 AND id <> start
), local AS (
  SELECT id FROM far JOIN GRAPH_TABLE (snb
    MATCH (b:person)-[:lives_in]->(:place)-[:part_of]->(c:place) COLUMNS (b.id, c.name AS country)) USING (id)
  JOIN params ON country = bi10_country
), on_topic AS (
  SELECT DISTINCT message_id FROM GRAPH_TABLE (snb
    MATCH (m:message)-[:has_tag]->(:tag)-[:has_type]->(k:tagclass)
    COLUMNS (m.id AS message_id, k.name AS kind))
  JOIN params ON kind = bi10_tag_class
), picked AS (
  SELECT id, message_id FROM local JOIN GRAPH_TABLE (snb
    MATCH (b:person)<-[:has_creator]-(m:message) COLUMNS (b.id, m.id AS message_id)) USING (id)
  WHERE message_id IN (SELECT message_id FROM on_topic)
)
SELECT p.id, t.tag, count(*) AS messages
FROM picked p JOIN GRAPH_TABLE (snb
  MATCH (m:message)-[:has_tag]->(t:tag) COLUMNS (m.id AS message_id, t.name AS tag)) t ON t.message_id = p.message_id
GROUP BY p.id, t.tag
ORDER BY messages DESC, t.tag, p.id LIMIT 100;
