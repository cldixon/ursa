WITH about AS (SELECT h.message_id FROM has_tag h JOIN tag t ON t.id = h.tag_id WHERE t.name = (SELECT bi7_tag FROM params))
SELECT t.name, count(*) AS replies
FROM about a JOIN message c ON c.reply_of = a.message_id JOIN has_tag h ON h.message_id = c.id JOIN tag t ON t.id = h.tag_id
WHERE c.id NOT IN (SELECT message_id FROM about)
GROUP BY t.name ORDER BY replies DESC, t.name LIMIT 100;
