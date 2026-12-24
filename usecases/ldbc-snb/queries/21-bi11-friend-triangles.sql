-- BI11: how many groups of three mutual friends live in one country and became friends in a given period?
SELECT count(*) AS triangles
FROM GRAPH_TABLE (snb
  MATCH (a:person)-[x:knows]->(b:person)-[y:knows]->(c:person)<-[z:knows]-(a),
        (a)-[:lives_in]->(:place)-[:part_of]->(home:place),
        (b)-[:lives_in]->(:place)-[:part_of]->(home),
        (c)-[:lives_in]->(:place)-[:part_of]->(home)
  WHERE a.id < b.id AND b.id < c.id
  COLUMNS (home.name AS country, x.created AS xc, y.created AS yc, z.created AS zc))
CROSS JOIN params
WHERE country = bi_country AND xc BETWEEN bi_start AND bi_end
  AND yc BETWEEN bi_start AND bi_end AND zc BETWEEN bi_start AND bi_end;
