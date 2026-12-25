SELECT p.id, p.first_name, p.last_name, c.created, c.id AS comment_id, c.content
FROM message m JOIN message c ON c.reply_of = m.id JOIN person p ON p.id = c.creator_id
WHERE m.creator_id = (SELECT ic8_person FROM params)
ORDER BY c.created DESC, c.id LIMIT 20;
