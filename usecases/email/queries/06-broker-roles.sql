-- What kind of go-between are people: inside their department, at its door, or between two others?
-- Gould and Fernandez's five roles: a wrote to b, b wrote to c, and a never wrote to c. b is the broker.
WITH b AS (
  SELECT * FROM brokerage_roles(office, groups => (SELECT id, department FROM people))
), r AS (
  SELECT 'coordinator: all three in one department' AS role, id, coordinator AS n FROM b
  UNION ALL SELECT 'consultant: an outsider between two of one department', id, itinerant FROM b
  UNION ALL SELECT 'gatekeeper: lets others into their department', id, gatekeeper FROM b
  UNION ALL SELECT 'representative: speaks for their department', id, representative FROM b
  UNION ALL SELECT 'liaison: between two departments, in neither', id, liaison FROM b
)
SELECT role, sum(n) AS open_chains, round(CAST(sum(n) AS DOUBLE) / sum(sum(n)) OVER (), 4) AS share,
       count(*) AS people, max(n) AS most_by_one, first_value(id ORDER BY n DESC, id) AS who
FROM r WHERE n > 0 GROUP BY role
ORDER BY open_chains DESC, role;
