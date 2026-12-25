-- BI17: whose message on a tag seems to have travelled from their forum into another one they are not in?
WITH about AS (
  SELECT id, creator_id, created, forum_id FROM GRAPH_TABLE (snb
    MATCH ANY SHORTEST (m:message)-[:reply_of]->*(root:message),
          (root)-[:posted_in]->(f:forum), (m)-[:has_tag]->(t:tag)
    COLUMNS (m.id, m.creator_id, m.created, f.id AS forum_id, t.name AS tag))
  WHERE tag = (SELECT bi17_tag FROM params)
), discussed AS (
  -- A message on the tag, with a reply on the tag, and a forum both writers are in.
  SELECT forum_id, message_id, comment_id FROM GRAPH_TABLE (snb
    MATCH (f:forum)-[:has_member]->(w:person)<-[:has_creator]-(m:message)<-[:reply_of]-(c:message)
          -[:has_creator]->(r:person)<-[:has_member]-(f)
    WHERE w.id <> r.id
    COLUMNS (f.id AS forum_id, m.id AS message_id, c.id AS comment_id))
  WHERE comment_id IN (SELECT id FROM about)
)
SELECT m1.creator_id AS id, count(DISTINCT m2.id) AS messages
FROM about m1
JOIN discussed d ON d.forum_id = m1.forum_id
JOIN about m2 ON m2.id = d.message_id AND m2.forum_id <> m1.forum_id AND epoch_ms(m2.created) - epoch_ms(m1.created) > (SELECT bi17_hours FROM params) * 3600000
LEFT JOIN has_member x ON x.forum_id = m2.forum_id AND x.person_id = m1.creator_id
WHERE x.person_id IS NULL
GROUP BY m1.creator_id
ORDER BY messages DESC, m1.creator_id LIMIT 10;
