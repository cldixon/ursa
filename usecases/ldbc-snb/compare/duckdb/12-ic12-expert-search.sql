WITH RECURSIVE classes AS (
  SELECT id FROM tagclass WHERE name = (SELECT ic12_tag_class FROM params)
  UNION
  SELECT t.id FROM tagclass t JOIN classes c ON t.parent_id = c.id)
SELECT p.id, p.first_name, p.last_name, string_agg(DISTINCT t.name, ';' ORDER BY t.name) AS tags,
       count(DISTINCT c.id) AS replies
FROM knows k JOIN person p ON p.id = k.dst JOIN message c ON c.creator_id = p.id
JOIN message m ON m.id = c.reply_of AND m.is_post
JOIN has_tag h ON h.message_id = m.id JOIN tag t ON t.id = h.tag_id
WHERE k.src = (SELECT ic12_person FROM params) AND t.class_id IN (SELECT id FROM classes)
GROUP BY p.id, p.first_name, p.last_name ORDER BY replies DESC, p.id LIMIT 20;
