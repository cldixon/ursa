-- Does the simulated spread behave where the answer is known? At certainty it must reach exactly who the links reach.
WITH s AS (SELECT id FROM voterank(office, k => 1)),
     linked AS (SELECT id, hops FROM distances(office, source => (SELECT id FROM s))),
     sure AS (SELECT * FROM cascade(office, seeds => (SELECT id FROM s), probability => 1.0, runs => 3, seed => 1))
SELECT count(l.id) AS reached_by_links, count(CASE WHEN c.reached_share = 1 THEN 1 END) AS reached_at_certainty,
       count(CASE WHEN (l.id IS NOT NULL) <> (c.reached_share = 1) THEN 1 END) AS disagreements,
       count(CASE WHEN l.hops <> c.mean_step THEN 1 END) AS at_another_step,
       (SELECT mean_size FROM cascade_size(office, seeds => (SELECT id FROM s), probability => 0.0, runs => 3)) AS size_at_zero_chance
FROM sure c LEFT JOIN linked l ON l.id = c.id;
