-- Question: what does the network look like? Every airport's map position and
-- its position in a force-directed layout (layout_fr), which places airports
-- by their routes alone. map.py draws the first; the Shell can draw either.
-- Not checked against expected/: a layout's floats are not a stable answer.
SELECT a.code, a.lon, a.lat, l.x, l.y
FROM layout_fr(flights, seed => 1) l
JOIN airports a ON a.id = l.id
ORDER BY a.code, a.lon;
