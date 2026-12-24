-- IC8: what are the latest replies to this person's messages, and who wrote them?
SELECT id, first_name, last_name, created, comment_id, content
FROM GRAPH_TABLE (snb
  MATCH (a:person WHERE a.id IN (SELECT ic8_person FROM params))<-[:has_creator]-(:message)
        <-[:reply_of]-(c:message)-[:has_creator]->(b:person)
  COLUMNS (b.id, b.first_name, b.last_name, c.created, c.id AS comment_id, c.content))
ORDER BY created DESC, comment_id LIMIT 20;
