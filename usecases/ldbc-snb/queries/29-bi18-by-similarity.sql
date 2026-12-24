-- BI18 again, as a function call: common_neighbors between people with the same interest who do not know each other.
WITH fans AS (
  SELECT id FROM GRAPH_TABLE (snb MATCH (b:person)-[:has_interest]->(t:tag) COLUMNS (b.id, t.name AS tag))
  JOIN params ON tag = bi_interest
)
SELECT s.id AS person1, s.other AS person2, s.shared AS mutual_friends
FROM node_similarity(snb, person, knows, metric => 'common_neighbors', direction => 'out',
                     pairs => (SELECT a.id, b.id FROM fans a JOIN fans b ON a.id <> b.id)) s
LEFT JOIN knows k ON k.src = s.id AND k.dst = s.other
WHERE k.src IS NULL AND s.shared > 0
ORDER BY mutual_friends DESC, person1, person2 LIMIT 20;
