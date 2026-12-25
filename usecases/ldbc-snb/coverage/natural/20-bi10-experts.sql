-- BI10: which people three or four steps away, in a given country, write about a kind of topic, and with which tags?
WITH picked AS (
  SELECT DISTINCT id, message_id FROM GRAPH_TABLE (snb
    MATCH p = ANY SHORTEST (a:person WHERE a.id IN (SELECT bi10_person FROM params))-[:knows]->{1,4}(b:person),
          (b)-[:lives_in]->(:place)-[:part_of]->(c:place),
          (b)<-[:has_creator]-(m:message)-[:has_tag]->(:tag)-[:has_type]->(k:tagclass)
    COLUMNS (a.id AS start, b.id, path_length(p) AS distance, c.name AS country, k.name AS kind, m.id AS message_id))
  WHERE distance >= 3 AND id <> start
    AND country = (SELECT bi10_country FROM params) AND kind = (SELECT bi10_tag_class FROM params)
)
SELECT p.id, t.tag, count(*) AS messages
FROM picked p JOIN GRAPH_TABLE (snb
  MATCH (m:message)-[:has_tag]->(t:tag) COLUMNS (m.id AS message_id, t.name AS tag)) t ON t.message_id = p.message_id
GROUP BY p.id, t.tag
ORDER BY messages DESC, t.tag, p.id LIMIT 100;
