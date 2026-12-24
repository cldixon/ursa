-- BI18: which people share an interest and mutual friends but do not know each other yet?
WITH pairs AS (
  SELECT person1, person2, count(*) AS mutual_friends FROM GRAPH_TABLE (snb
    MATCH (t:tag)<-[e1:has_interest]-(a:person)-[e2:knows]->(n1:person)<-[e3:knows]-(b:person)-[e4:has_interest]->(t:tag)
    WHERE a.id <> b.id
    COLUMNS (a.id AS person1, b.id AS person2, t.name AS tag))
  WHERE tag = (SELECT bi_interest FROM params)
  GROUP BY person1, person2
)
SELECT p.* FROM pairs p LEFT JOIN knows k ON k.src = p.person1 AND k.dst = p.person2
WHERE k.src IS NULL
ORDER BY p.mutual_friends DESC, p.person1, p.person2 LIMIT 20;
