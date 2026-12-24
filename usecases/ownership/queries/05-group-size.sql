-- Question: which ultimate parents have the most entities under them, how deep
-- do they go, and across how many countries?
SELECT t.key AS ultimate_parent, t.name, count(*) AS entities_under_it,
       max(w.levels) AS levels, count(DISTINCT e.country) AS countries
FROM walked_tops w
JOIN entities e ON e.id = w.id
JOIN entities t ON t.id = w.root
GROUP BY t.key, t.name
ORDER BY entities_under_it DESC, ultimate_parent
LIMIT 20;
