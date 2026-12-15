-- Question: which airport's closure strands the most passengers?
-- 15-worst-closure counts the airports a closure cuts off; here each airport
-- is weighted by the passengers who board there, so stranded_passengers is
-- the traffic of the towns left with no way into the network. One call checks
-- every airport. The sample has no passengers: stranded_passengers is 0
-- there, and the order falls back to the airports stranded.
SELECT a.code, a.city, p.stranded,
       CAST(p.stranded_weight AS BIGINT) AS stranded_passengers
FROM articulation_points(
       flights,
       values => (SELECT src, sum(passengers) FROM routes GROUP BY src)) p
JOIN airports a USING (id)
WHERE p.articulation_point
ORDER BY p.stranded_weight DESC NULLS LAST, p.stranded DESC, a.code
LIMIT 10;
