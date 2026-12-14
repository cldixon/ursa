-- Question: does the route network fall into regions, and what are they?
-- Louvain groups airports that have more routes among themselves than with
-- the rest. Each row is one of the ten largest groups: its size, its busiest
-- airport, and the countries with the most airports in it.
WITH groups AS (
  SELECT l.id, l.louvain AS grp, d.degree
  FROM louvain(flights, seed => 1) l
  JOIN degree(flights, direction => 'both') d ON d.id = l.id
), sized AS (
  SELECT grp, count(*) AS airports FROM groups GROUP BY grp
), hub AS (
  SELECT grp, code FROM (
    SELECT g.grp, a.code,
           row_number() OVER (PARTITION BY g.grp ORDER BY g.degree DESC, a.code) AS r
    FROM groups g JOIN airports a ON a.id = g.id) WHERE r = 1
), countries AS (
  SELECT grp, string_agg(country, ', ' ORDER BY n DESC, country) AS top_countries FROM (
    SELECT grp, country, n,
           row_number() OVER (PARTITION BY grp ORDER BY n DESC, country) AS r
    FROM (SELECT g.grp, a.country, count(*) AS n
          FROM groups g JOIN airports a ON a.id = g.id GROUP BY g.grp, a.country))
  WHERE r <= 3 GROUP BY grp
)
SELECT s.airports, h.code AS busiest, c.top_countries
FROM sized s JOIN hub h USING (grp) JOIN countries c USING (grp)
ORDER BY s.airports DESC, h.code
LIMIT 10;
