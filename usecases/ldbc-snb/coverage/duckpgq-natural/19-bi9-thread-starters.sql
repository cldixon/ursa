-- BI9: who starts the conversations that grow longest in a given period?
WITH thread AS (
  SELECT * FROM GRAPH_TABLE (snb
    MATCH ANY SHORTEST (m:message)-[e1:reply_of]->*(root:message WHERE root.is_post)
    COLUMNS (m.id AS message_id, root.id AS root_id))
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
