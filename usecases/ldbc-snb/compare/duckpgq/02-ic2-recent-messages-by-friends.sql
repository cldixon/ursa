-- IC2: what have this person's friends posted most recently, before a given day?
WITH friends AS (
  SELECT id FROM GRAPH_TABLE (snb MATCH (a:person)-[e1:knows]->(b:person) COLUMNS (a.id AS start, b.id))
  JOIN params ON start = ic2_person
)
SELECT id, first_name, last_name, message_id, content, created
FROM friends JOIN GRAPH_TABLE (snb
  MATCH (b:person)<-[e1:has_creator]-(m:message)
  COLUMNS (b.id, b.first_name, b.last_name, m.id AS message_id, coalesce(m.image_file, m.content) AS content, m.created)) USING (id)
WHERE created < (SELECT ic2_max_date FROM params)
ORDER BY created DESC, message_id LIMIT 20;
