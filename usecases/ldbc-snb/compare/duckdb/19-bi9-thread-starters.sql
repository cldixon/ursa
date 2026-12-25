WITH RECURSIVE thread AS (
  SELECT id, id AS root_id, forum_id FROM message WHERE is_post
  UNION ALL
  SELECT m.id, t.root_id, t.forum_id FROM message m JOIN thread t ON m.reply_of = t.id),
sized AS (
  SELECT th.root_id, count(*) AS n FROM thread th JOIN message m ON m.id = th.id
  WHERE m.created BETWEEN (SELECT bi9_start FROM params) AND (SELECT bi9_end FROM params) GROUP BY th.root_id)
SELECT p.id, p.first_name, p.last_name, count(*) AS threads, CAST(sum(s.n) AS BIGINT) AS messages
FROM sized s JOIN message r ON r.id = s.root_id JOIN person p ON p.id = r.creator_id
WHERE r.created BETWEEN (SELECT bi9_start FROM params) AND (SELECT bi9_end FROM params)
GROUP BY ALL ORDER BY messages DESC, p.id LIMIT 100;
