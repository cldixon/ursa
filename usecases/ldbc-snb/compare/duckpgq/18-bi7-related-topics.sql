-- BI7: when people reply to messages on a given tag, which other tags do they bring in?
WITH about AS (
  SELECT message_id FROM GRAPH_TABLE (snb
    MATCH (m:message)-[e1:has_tag]->(t:tag) COLUMNS (m.id AS message_id, t.name AS tag))
  WHERE tag = (SELECT bi7_tag FROM params)
)
SELECT name, count(*) AS replies
FROM GRAPH_TABLE (snb
  MATCH (given:tag)<-[e1:has_tag]-(m:message)<-[e2:reply_of]-(c:message)-[e3:has_tag]->(t:tag)
  COLUMNS (given.name AS given, c.id AS comment_id, t.name))
WHERE given = (SELECT bi7_tag FROM params) AND comment_id NOT IN (SELECT message_id FROM about)
GROUP BY name
ORDER BY replies DESC, name LIMIT 100;
