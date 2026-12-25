-- BI11: how many groups of three mutual friends live in one country and became friends in a given period?
SELECT count(*) AS triangles
FROM GRAPH_TABLE (snb
  MATCH (a:person)-[x:knows]->(b:person)-[y:knows]->(c:person)<-[z:knows]-(a:person),
        (a:person)-[e1:lives_in]->(n1:place)-[e2:part_of]->(home:place),
        (b:person)-[e3:lives_in]->(n2:place)-[e4:part_of]->(home:place),
        (c:person)-[e5:lives_in]->(n3:place)-[e6:part_of]->(home:place)
  WHERE a.id < b.id AND b.id < c.id
  COLUMNS (home.name AS country, x.created AS xc, y.created AS yc, z.created AS zc))
CROSS JOIN params
WHERE country = bi_country AND xc BETWEEN bi_start AND bi_end
  AND yc BETWEEN bi_start AND bi_end AND zc BETWEEN bi_start AND bi_end;
