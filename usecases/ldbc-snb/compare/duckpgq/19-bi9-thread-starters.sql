-- BI9: who starts the conversations that grow longest in a given period?
WITH RECURSIVE thread AS (
  SELECT id AS message_id, id AS root_id FROM message WHERE is_post
  UNION ALL
  SELECT c.src, t.root_id FROM thread t JOIN reply_of c ON c.dst = t.message_id
)
SELECT b.id, first_name, last_name, count(DISTINCT root_id) AS threads, count(*) AS messages
FROM thread JOIN message m ON m.id = message_id
JOIN GRAPH_TABLE (snb
  MATCH (root:message)-[e1:has_creator]->(b:person)
  COLUMNS (root.id AS root_id, root.created AS started, b.id, b.first_name, b.last_name)) b USING (root_id)
CROSS JOIN params
WHERE started BETWEEN bi9_start AND bi9_end AND m.created BETWEEN bi9_start AND bi9_end
GROUP BY b.id, first_name, last_name
ORDER BY messages DESC, b.id LIMIT 100;
