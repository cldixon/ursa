-- BI11: how many groups of three mutual friends live in one country and became friends in a given period?
WITH local AS (
  SELECT person_id FROM GRAPH_TABLE (snb
    MATCH (p:person)-[e1:lives_in]->(ci:place)-[e2:part_of]->(co:place)
    COLUMNS (p.id AS person_id, co.name AS country))
  WHERE country = (SELECT bi11_country FROM params)
)
SELECT count(*) AS triangles
FROM GRAPH_TABLE (snb
  MATCH (a:person WHERE a.id IN (SELECT person_id FROM local))-[x:knows]->(b:person WHERE b.id IN (SELECT person_id FROM local))
        -[y:knows]->(c:person WHERE c.id IN (SELECT person_id FROM local))<-[z:knows]-(a:person)
  WHERE a.id < b.id AND b.id < c.id
  COLUMNS (x.created AS xc, y.created AS yc, z.created AS zc))
CROSS JOIN params
WHERE xc BETWEEN bi11_start AND bi11_end AND yc BETWEEN bi11_start AND bi11_end AND zc BETWEEN bi11_start AND bi11_end;
