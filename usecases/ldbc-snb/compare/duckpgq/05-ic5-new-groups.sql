-- IC5: which forums did friends and friends of friends join after a given day, and how much did they post there?
WITH circle AS (
  SELECT id FROM GRAPH_TABLE (snb
    MATCH ANY SHORTEST (a:person WHERE a.id IN (SELECT ic5_person FROM params))-[e1:knows]->{1,2}(b:person)
    COLUMNS (a.id AS start, b.id)) CROSS JOIN params
  WHERE id <> start
), joined AS (
  SELECT id, forum_id, title FROM circle JOIN GRAPH_TABLE (snb
    MATCH (b:person)<-[j:has_member]-(f:forum)
    COLUMNS (b.id, f.id AS forum_id, f.title, j.joined)) USING (id)
  WHERE joined > (SELECT ic5_min_date FROM params)
), posted AS (
  SELECT id, forum_id, count(*) AS posts FROM GRAPH_TABLE (snb
    MATCH (b:person)<-[e1:has_creator]-(n1:message)-[e2:posted_in]->(f:forum)
    COLUMNS (b.id, f.id AS forum_id))
  GROUP BY id, forum_id
)
SELECT j.forum_id, j.title, CAST(coalesce(sum(p.posts), 0) AS BIGINT) AS posts
FROM joined j LEFT JOIN posted p ON p.id = j.id AND p.forum_id = j.forum_id
GROUP BY j.forum_id, j.title
ORDER BY posts DESC, j.forum_id LIMIT 20;
