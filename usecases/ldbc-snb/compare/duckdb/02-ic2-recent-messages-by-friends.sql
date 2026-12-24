SELECT p.id, p.first_name, p.last_name, m.id AS message_id, coalesce(m.image_file, m.content) AS content, m.created
FROM knows k JOIN person p ON p.id = k.dst JOIN message m ON m.creator_id = p.id
WHERE k.src = (SELECT ic2_person FROM params) AND m.created < (SELECT ic2_max_date FROM params)
ORDER BY m.created DESC, m.id LIMIT 20;
