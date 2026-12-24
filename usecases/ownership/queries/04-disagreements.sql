-- Question: where the two disagree, why? And what does the walked top itself say
-- about its missing direct parent?
SELECT d.reason, count(*) AS entities, count(DISTINCT d.walked) AS walked_tops,
       count(*) FILTER (WHERE e.registration = 'LAPSED') AS with_a_lapsed_lei,
       count(*) FILTER (WHERE t.no_direct_parent = 'NO_LEI') AS top_parent_has_no_lei,
       count(*) FILTER (WHERE t.no_direct_parent = 'NON_PUBLIC') AS top_parent_not_public,
       count(*) FILTER (WHERE t.no_direct_parent IN
         ('NON_CONSOLIDATING', 'NATURAL_PERSONS', 'NO_KNOWN_PERSON')) AS top_says_it_is_the_top
FROM disagreement_reasons d
JOIN entities e ON e.id = d.id
JOIN entities t ON t.id = d.walked
GROUP BY d.reason
ORDER BY d.reason;
