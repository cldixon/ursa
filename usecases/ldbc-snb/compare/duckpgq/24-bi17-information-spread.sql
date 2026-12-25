-- BI17: whose message on a tag seems to have travelled from their forum into another one they are not in?
WITH thread AS (
  SELECT * FROM GRAPH_TABLE (snb
    MATCH ANY SHORTEST (m:message)-[e1:reply_of]->*(root:message WHERE root.is_post)
    COLUMNS (m.id AS message_id, root.id AS root_id))
), about AS (
  SELECT message_id AS id, writer AS creator_id, written AS created, root.forum_id FROM GRAPH_TABLE (snb
    MATCH (m:message)-[e1:has_tag]->(t:tag)
    COLUMNS (m.id AS message_id, m.creator_id AS writer, m.created AS written, t.name AS tag))
  JOIN params ON tag = bi17_tag JOIN thread USING (message_id) JOIN message root ON root.id = root_id
), discussed AS (
  -- A message on the tag, with a reply on the tag, and a forum both writers are in.
  SELECT DISTINCT forum_id, message_id FROM GRAPH_TABLE (snb
    MATCH (f:forum)-[e1:has_member]->(w:person)<-[e2:has_creator]-(m:message)<-[e3:reply_of]-(c:message)
          -[e4:has_creator]->(r:person)<-[e5:has_member]-(f:forum),
          (m:message)-[e6:has_tag]->(t:tag)<-[e7:has_tag]-(c:message)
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
