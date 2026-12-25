-- IC7: who liked this person's messages most recently, how long after they were written, and are they friends?
WITH liked AS (
  SELECT *, row_number() OVER (PARTITION BY id ORDER BY liked_at DESC, message_id) AS rank
  FROM GRAPH_TABLE (snb
    MATCH (a:person WHERE a.id = (SELECT ic7_person FROM params))<-[:has_creator]-(m:message)<-[l:likes]-(b:person)
    COLUMNS (a.id AS start, b.id, b.first_name, b.last_name, l.created AS liked_at, m.id AS message_id,
             coalesce(m.image_file, m.content) AS content, m.created))
  JOIN params ON start = ic7_person
), friends AS (
  SELECT id FROM GRAPH_TABLE (snb MATCH (a:person)-[:knows]->(b:person) COLUMNS (a.id AS start, b.id))
  JOIN params ON start = ic7_person
)
SELECT l.id, first_name, last_name, liked_at, message_id, content,
       CAST(floor((epoch_ms(liked_at) - epoch_ms(created)) / 60000.0) AS BIGINT) AS minutes_latency,
       f.id IS NULL AS is_new
FROM liked l LEFT JOIN friends f ON f.id = l.id
WHERE rank = 1
ORDER BY liked_at DESC, l.id LIMIT 20;
