-- IC10: which friends of friends, born under a given star sign, post most about this person's interests?
WITH foaf AS (
  SELECT id FROM GRAPH_TABLE (snb
    MATCH p = ANY SHORTEST (a:person WHERE a.id IN (SELECT ic10_person FROM params))-[e1:knows]->{1,2}(b:person)
    COLUMNS (a.id AS start, b.id, b.birthday, path_length(p) AS distance)) CROSS JOIN params
  WHERE distance = 2 AND id <> start
    AND ((extract(month FROM birthday) = ic10_month AND extract(day FROM birthday) >= 21)
      OR (extract(month FROM birthday) = ic10_month % 12 + 1 AND extract(day FROM birthday) < 22))
), posts AS (
  SELECT id, message_id FROM foaf JOIN GRAPH_TABLE (snb
    MATCH (b:person)<-[e1:has_creator]-(m:message WHERE m.is_post)
    COLUMNS (b.id, m.id AS message_id)) USING (id)
), interests AS (
  SELECT tag_id FROM GRAPH_TABLE (snb MATCH (a:person)-[e1:has_interest]->(t:tag) COLUMNS (a.id AS start, t.id AS tag_id))
  JOIN params ON start = ic10_person
), common AS (
  SELECT DISTINCT message_id FROM interests JOIN GRAPH_TABLE (snb
    MATCH (m:message)-[e1:has_tag]->(t:tag)
    COLUMNS (m.id AS message_id, t.id AS tag_id)) USING (tag_id)
), scored AS (
  SELECT p.id, sum(CASE WHEN c.message_id IS NULL THEN -1 ELSE 1 END) AS score
  FROM posts p LEFT JOIN common c ON c.message_id = p.message_id
  GROUP BY p.id
)
SELECT h.id, h.first_name, h.last_name, coalesce(s.score, 0) AS score, h.gender, h.city
FROM foaf f JOIN GRAPH_TABLE (snb
  MATCH (b:person)-[e1:lives_in]->(c:place)
  COLUMNS (b.id, b.first_name, b.last_name, b.gender, c.name AS city)) h ON h.id = f.id
LEFT JOIN scored s ON s.id = f.id
ORDER BY score DESC, h.id LIMIT 10;
