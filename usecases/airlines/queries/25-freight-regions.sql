-- Question: does the freight network fall into regions, and what anchors
-- them?
-- Louvain on the freight network, each route weighted by its pounds of
-- freight (as 07-regions does for routes). Each row is one of the eight
-- largest regions: its airports, its share of all freight loaded, and its
-- three busiest airports by freight loaded. T-100 only.
WITH f AS (
  SELECT id, louvain AS grp FROM louvain(freight, weight => freight, seed => 1)
), loaded AS (
  SELECT src AS id, sum(freight) AS freight FROM freight_routes GROUP BY src
), members AS (
  SELECT f.grp, a.code, coalesce(l.freight, 0) AS freight,
         row_number() OVER (PARTITION BY f.grp ORDER BY coalesce(l.freight, 0) DESC, a.code) AS r
  FROM f JOIN all_airports a ON a.id = f.id LEFT JOIN loaded l ON l.id = f.id
)
SELECT count(*) AS airports,
       round(100.0 * sum(freight) / (SELECT sum(freight) FROM freight_routes), 1) AS pct_of_freight,
       string_agg(CASE WHEN r <= 3 THEN code END, ' ' ORDER BY r) AS busiest
FROM members
GROUP BY grp
ORDER BY airports DESC, busiest
LIMIT 8;
