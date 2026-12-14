-- Question: if Denver closed, which airports would lose every connection to the
-- rest of the world's network?
-- The main network is the largest connected component (routes taken in either
-- direction). An airport in it before the closure and outside it after is cut off.
WITH before AS (
  SELECT id, connected_components AS c FROM connected_components(flights)
), main_before AS (
  SELECT c FROM before GROUP BY c ORDER BY count(*) DESC LIMIT 1
), after AS (
  -- The same network with Denver closed: the airport and every route at it.
  SELECT id, connected_components AS c
  FROM connected_components(flights, exclude => (SELECT id FROM airports WHERE code = 'DEN'))
), main_after AS (
  SELECT c FROM after GROUP BY c ORDER BY count(*) DESC LIMIT 1
)
SELECT a.code, a.name, a.city
FROM before b JOIN airports a ON a.id = b.id
WHERE b.c = (SELECT c FROM main_before)
  AND a.code <> 'DEN'
  AND b.id NOT IN (SELECT id FROM after WHERE c = (SELECT c FROM main_after))
ORDER BY a.code;
