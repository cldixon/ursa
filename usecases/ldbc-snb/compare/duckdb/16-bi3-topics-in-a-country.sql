WITH RECURSIVE thread AS (
  SELECT id, id AS root_id, forum_id FROM message WHERE is_post
  UNION ALL
  SELECT m.id, t.root_id, t.forum_id FROM message m JOIN thread t ON m.reply_of = t.id)
SELECT f.id, f.title, f.created, f.moderator_id, count(*) AS messages
FROM thread th JOIN forum f ON f.id = th.forum_id JOIN person p ON p.id = f.moderator_id
JOIN place ci ON ci.id = p.city_id JOIN place co ON co.id = ci.part_of
WHERE co.name = (SELECT bi3_country FROM params)
  AND EXISTS (SELECT 1 FROM has_tag h JOIN tag t ON t.id = h.tag_id JOIN tagclass c ON c.id = t.class_id
              WHERE h.message_id = th.id AND c.name = (SELECT bi3_tag_class FROM params))
GROUP BY ALL ORDER BY messages DESC, f.id LIMIT 20;
