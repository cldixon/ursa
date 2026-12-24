-- Question: how many entities give a direct parent, and what reason do the others
-- give for having none?
SELECT CASE WHEN p.src IS NOT NULL THEN 'gives a direct parent'
            ELSE coalesce(e.no_direct_parent, 'no parent and no reason') END AS says,
       count(*) AS entities, count(r.id) AS records_an_ultimate_parent
FROM lei_entities e
LEFT JOIN (SELECT DISTINCT src FROM direct_parents) p ON p.src = e.id
LEFT JOIN (SELECT DISTINCT id FROM recorded_tops) r ON r.id = e.id
GROUP BY says
ORDER BY entities DESC, says;
