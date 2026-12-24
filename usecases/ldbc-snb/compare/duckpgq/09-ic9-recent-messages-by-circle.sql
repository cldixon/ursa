-- IC9: what have friends and friends of friends posted most recently, before a given day?
WITH circle AS (
  SELECT id FROM GRAPH_TABLE (snb
    MATCH ANY SHORTEST (a:person WHERE a.id IN (SELECT ic9_person FROM params))-[e1:knows]->{1,2}(b:person)
    COLUMNS (a.id AS start, b.id)) CROSS JOIN params
  WHERE id <> start
)
SELECT id, first_name, last_name, message_id, content, created
FROM circle JOIN GRAPH_TABLE (snb
  MATCH (b:person)<-[e1:has_creator]-(m:message)
  COLUMNS (b.id, b.first_name, b.last_name, m.id AS message_id, coalesce(m.image_file, m.content) AS content, m.created)) USING (id)
WHERE created < (SELECT ic9_max_date FROM params)
ORDER BY created DESC, message_id LIMIT 20;
