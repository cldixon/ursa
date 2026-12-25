-- IC8: what are the latest replies to this person's messages, and who wrote them?
SELECT id, first_name, last_name, created, comment_id, content
FROM GRAPH_TABLE (snb
  MATCH (a:person)<-[e1:has_creator]-(n1:message)<-[e2:reply_of]-(c:message)-[e3:has_creator]->(b:person)
  COLUMNS (a.id AS start, b.id, b.first_name, b.last_name, c.created, c.id AS comment_id, c.content))
JOIN params ON start = ic8_person
ORDER BY created DESC, comment_id LIMIT 20;
