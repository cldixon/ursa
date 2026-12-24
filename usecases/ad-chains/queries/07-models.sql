-- Question: which models have the most ADs in force, and how many aircraft do those reach?
SELECT m.id AS model, count(*) AS ads_in_force,
       (SELECT count(*) FROM registered_as r WHERE r.dst = m.id) AS aircraft
FROM model m
JOIN applies_to t ON t.dst = m.id
JOIN in_force f ON f.id = t.src
GROUP BY m.id
ORDER BY ads_in_force DESC, model
LIMIT 20;
