-- IC7: who liked this person's messages most recently, how long after they were written, and are they friends?
WITH liked AS (
  SELECT *, row_number() OVER (PARTITION BY id ORDER BY liked_at DESC, message_id) AS rank
  FROM GRAPH_TABLE (snb
    MATCH (a:person WHERE a.id IN (SELECT ic7_person FROM params))<-[:has_creator]-(m:message)<-[l:likes]-(b:person)
    COLUMNS (b.id, b.first_name, b.last_name, l.created AS liked_at, m.id AS message_id,
             coalesce(m.image_file, m.content) AS content, m.created))
), friends AS (
  SELECT * FROM GRAPH_TABLE (snb
    MATCH (a:person WHERE a.id IN (SELECT ic7_person FROM params))-[:knows]->(b:person)
    COLUMNS (b.id))
)
SELECT id, first_name, last_name, liked_at, message_id, content,
       CAST(floor((epoch_ms(liked_at) - epoch_ms(created)) / 60000.0) AS BIGINT) AS minutes_latency,
       id NOT IN (SELECT id FROM friends) AS is_new
FROM liked WHERE rank = 1
ORDER BY liked_at DESC, id LIMIT 20;
