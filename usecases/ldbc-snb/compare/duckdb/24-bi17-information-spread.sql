WITH RECURSIVE thread AS (
  SELECT id, id AS root_id, forum_id FROM message WHERE is_post
  UNION ALL
  SELECT m.id, t.root_id, t.forum_id FROM message m JOIN thread t ON m.reply_of = t.id),
about AS (
  SELECT m.id, m.creator_id, m.created, m.reply_of, th.forum_id FROM message m JOIN thread th ON th.id = m.id
  WHERE m.id IN (SELECT h.message_id FROM has_tag h JOIN tag t ON t.id = h.tag_id WHERE t.name = (SELECT bi17_tag FROM params)))
SELECT m1.creator_id AS id, count(DISTINCT m2.id) AS messages
FROM about m1 JOIN about m2 ON epoch_ms(m2.created) - epoch_ms(m1.created) > (SELECT bi17_hours FROM params) * 3600000 AND m2.forum_id <> m1.forum_id
JOIN about c ON c.reply_of = m2.id
JOIN has_member b ON b.forum_id = m1.forum_id AND b.person_id = c.creator_id
JOIN has_member d ON d.forum_id = m1.forum_id AND d.person_id = m2.creator_id
WHERE b.person_id <> d.person_id
  AND NOT EXISTS (SELECT 1 FROM has_member x WHERE x.forum_id = m2.forum_id AND x.person_id = m1.creator_id)
GROUP BY m1.creator_id ORDER BY messages DESC, m1.creator_id LIMIT 10;
