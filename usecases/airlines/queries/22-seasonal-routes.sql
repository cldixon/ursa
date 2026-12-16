-- Question: which busy routes are seasonal?
-- Routes flown in fewer than 12 of the months, by passengers over the whole
-- window, with the months they were flown. T-100 only.
SELECT s.code AS src, d.code AS dst, count(*) AS months,
       CAST(sum(r.passengers) AS BIGINT) AS passengers,
       string_agg(CAST(r.year * 100 + r.month AS VARCHAR), ' ' ORDER BY r.year, r.month) AS flown
FROM monthly_routes r
JOIN airports s ON s.id = r.src
JOIN airports d ON d.id = r.dst
GROUP BY s.code, d.code
HAVING count(*) < 12
ORDER BY passengers DESC, src, dst
LIMIT 15;
