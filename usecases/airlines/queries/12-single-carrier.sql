-- Question: at which big airports do most routes have only one airline?
-- Among airports with at least 100 routes, the share of their routes that a
-- single airline operates: a rough measure of how little choice travellers
-- have. Codeshares are left out (a partner selling seats on the same plane is
-- not a second choice), and so are routes with no operator in the data.
WITH operated AS (SELECT * FROM routes WHERE operators > 0)
SELECT a.code, a.city, count(*) AS routes,
       sum(CASE WHEN r.operators = 1 THEN 1 ELSE 0 END) AS single_carrier,
       round(sum(CASE WHEN r.operators = 1 THEN 1 ELSE 0 END) * 1.0 / count(*), 3) AS share
FROM operated r JOIN airports a ON a.id IN (r.src, r.dst)
GROUP BY a.code, a.city
HAVING count(*) >= 100
ORDER BY share DESC, a.code
LIMIT 10;
