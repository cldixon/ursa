SELECT m.creator_id AS id, CAST(sum(r.n) AS BIGINT) AS replies, CAST(sum(l.n) AS BIGINT) AS likes, count(*) AS messages,
       CAST(count(*) + 2 * sum(r.n) + 10 * sum(l.n) AS BIGINT) AS score
FROM has_tag h JOIN tag t ON t.id = h.tag_id JOIN message m ON m.id = h.message_id,
LATERAL (SELECT count(*) AS n FROM message c WHERE c.reply_of = m.id) r,
LATERAL (SELECT count(*) AS n FROM likes x WHERE x.message_id = m.id) l
WHERE t.name = (SELECT bi5_tag FROM params)
GROUP BY m.creator_id ORDER BY score DESC, m.creator_id LIMIT 100;
