-- What kind of go-between are people: inside their department, at its door, or between two others?
-- Gould and Fernandez's five roles: a wrote to b, b wrote to c, and a never wrote to c. b is the broker.
WITH w AS (
  SELECT b, da, db, dc
  FROM GRAPH_TABLE (office
    MATCH (a)-[]->(b)-[]->(c)
    WHERE a.id <> c.id
    COLUMNS (a.id AS a, b.id AS b, c.id AS c,
             a.department AS da, b.department AS db, c.department AS dc))
  WHERE NOT EXISTS (SELECT 1 FROM links l WHERE l.src = a AND l.dst = c)
), r AS (
  SELECT b, CASE WHEN da = db AND db = dc THEN 'coordinator: all three in one department'
                 WHEN da = dc THEN 'consultant: an outsider between two of one department'
                 WHEN db = dc THEN 'gatekeeper: lets others into their department'
                 WHEN da = db THEN 'representative: speaks for their department'
                 ELSE 'liaison: between two departments, in neither' END AS role
  FROM w
), t AS (SELECT role, b, count(*) AS n FROM r GROUP BY role, b)
SELECT role, sum(n) AS open_chains, round(CAST(sum(n) AS DOUBLE) / sum(sum(n)) OVER (), 4) AS share,
       count(*) AS people, max(n) AS most_by_one, first_value(b ORDER BY n DESC, b) AS who
FROM t GROUP BY role
ORDER BY open_chains DESC, role;
