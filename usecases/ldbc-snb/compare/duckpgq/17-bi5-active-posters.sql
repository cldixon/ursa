-- BI5: who is most active on a given tag, counting their messages, the replies and the likes?
WITH about AS (
  SELECT * FROM GRAPH_TABLE (snb
    MATCH (b:person)<-[e1:has_creator]-(m:message)-[e2:has_tag]->(t:tag)
    COLUMNS (b.id, m.id AS message_id, t.name AS tag))
  WHERE tag = (SELECT bi5_tag FROM params)
), replies AS (
  SELECT message_id, count(*) AS n FROM GRAPH_TABLE (snb
    MATCH (m:message)<-[e1:reply_of]-(c:message) COLUMNS (m.id AS message_id))
  GROUP BY message_id
), liked AS (
  SELECT message_id, count(*) AS n FROM GRAPH_TABLE (snb
    MATCH (m:message)<-[e1:likes]-(b:person) COLUMNS (m.id AS message_id))
  GROUP BY message_id
)
SELECT a.id, sum(coalesce(r.n, 0)) AS replies, sum(coalesce(l.n, 0)) AS likes, count(*) AS messages,
       count(*) + 2 * sum(coalesce(r.n, 0)) + 10 * sum(coalesce(l.n, 0)) AS score
FROM about a LEFT JOIN replies r ON r.message_id = a.message_id LEFT JOIN liked l ON l.message_id = a.message_id
GROUP BY a.id
ORDER BY score DESC, a.id LIMIT 100;
