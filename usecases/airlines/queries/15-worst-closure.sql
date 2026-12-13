-- Question: which single airport's closure would strand the most others?
-- articulation_points reads routes as undirected and, for each airport whose
-- closure splits its component, counts the airports left outside the largest
-- piece (`stranded`). Denver's 18 is the same set as 05-denver-stranded.
SELECT a.code, a.city, a.country, p.pieces, p.stranded
FROM articulation_points(flights) p
JOIN airports a USING (id)
WHERE p.articulation_point
ORDER BY p.stranded DESC, a.code
LIMIT 10;
