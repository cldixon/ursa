WITH liked AS (
  SELECT l.person_id, l.created AS liked_at, m.id, m.image_file, m.content, m.created,
         row_number() OVER (PARTITION BY l.person_id ORDER BY l.created DESC, m.id) AS rn
  FROM likes l JOIN message m ON m.id = l.message_id WHERE m.creator_id = (SELECT ic7_person FROM params))
SELECT p.id, p.first_name, p.last_name, l.liked_at, l.id AS message_id, coalesce(l.image_file, l.content) AS content,
       CAST(floor(date_diff('millisecond', l.created, l.liked_at) / 60000.0) AS BIGINT) AS minutes_latency,
       NOT EXISTS (SELECT 1 FROM knows k WHERE k.src = (SELECT ic7_person FROM params) AND k.dst = p.id) AS is_new
FROM liked l JOIN person p ON p.id = l.person_id WHERE l.rn = 1
ORDER BY l.liked_at DESC, p.id LIMIT 20;
