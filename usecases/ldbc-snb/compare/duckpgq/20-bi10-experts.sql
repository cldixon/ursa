-- BI10: which people three or four steps away, in a given country, write about a kind of topic, and with which tags?
WITH far AS (
  SELECT id FROM GRAPH_TABLE (snb
    MATCH p = ANY SHORTEST (a:person WHERE a.id IN (SELECT bi10_person FROM params))-[e1:knows]->{1,4}(b:person)
    COLUMNS (a.id AS start, b.id, path_length(p) AS distance)) CROSS JOIN params
  WHERE distance >= 3 AND id <> start
), picked AS (
  SELECT DISTINCT id, message_id FROM far JOIN GRAPH_TABLE (snb
    MATCH (c:place)<-[e1:part_of]-(n1:place)<-[e2:lives_in]-(b:person)<-[e3:has_creator]-(m:message)
          -[e4:has_tag]->(n2:tag)-[e5:has_type]->(k:tagclass)
    COLUMNS (b.id, c.name AS country, k.name AS kind, m.id AS message_id)) USING (id)
  JOIN params ON country = bi10_country AND kind = bi10_tag_class
)
SELECT p.id, t.tag, count(*) AS messages
FROM picked p JOIN GRAPH_TABLE (snb
  MATCH (m:message)-[e1:has_tag]->(t:tag) COLUMNS (m.id AS message_id, t.name AS tag)) t ON t.message_id = p.message_id
GROUP BY p.id, t.tag
ORDER BY messages DESC, t.tag, p.id LIMIT 100;
