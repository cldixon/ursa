-- BI17: whose message on a tag seems to have travelled from their forum into another one they are not in?
WITH thread AS (
  SELECT * FROM GRAPH_TABLE (snb
    MATCH ANY SHORTEST (m:message)-[:reply_of]->*(root:message WHERE root.is_post)
    COLUMNS (m.id AS message_id, root.id AS root_id))
), about AS (
  SELECT message_id AS id, writer AS creator_id, written AS created, root.forum_id FROM GRAPH_TABLE (snb
    MATCH (m:message)-[:has_tag]->(t:tag)
    COLUMNS (m.id AS message_id, m.creator_id AS writer, m.created AS written, t.name AS tag))
  JOIN params ON tag = bi17_tag JOIN thread USING (message_id) JOIN message root ON root.id = root_id
), discussed AS (
  -- A message on the tag, with a reply on the tag, and a forum both writers are in.
  SELECT DISTINCT forum_id, message_id FROM GRAPH_TABLE (snb
    MATCH (f:forum)-[:has_member]->(w:person)<-[:has_creator]-(m:message)<-[:reply_of]-(c:message)
          -[:has_creator]->(r:person)<-[:has_member]-(f),
          (m)-[:has_tag]->(t:tag)<-[:has_tag]-(c)
    WHERE w.id <> r.id
    COLUMNS (f.id AS forum_id, m.id AS message_id, t.name AS tag))
  JOIN params ON tag = bi17_tag
)
SELECT m1.creator_id AS id, count(DISTINCT m2.id) AS messages
FROM about m1
JOIN discussed d ON d.forum_id = m1.forum_id
JOIN about m2 ON m2.id = d.message_id AND m2.forum_id <> m1.forum_id AND epoch_ms(m2.created) - epoch_ms(m1.created) > (SELECT bi17_hours FROM params) * 3600000
LEFT JOIN has_member x ON x.forum_id = m2.forum_id AND x.person_id = m1.creator_id
WHERE x.person_id IS NULL
GROUP BY m1.creator_id
ORDER BY messages DESC, m1.creator_id LIMIT 10;
