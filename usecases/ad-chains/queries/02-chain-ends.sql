-- Question: which ADs in force stand at the end of a chain, and what did each replace?
-- One hop() from every AD in force, back along "supersedes": the earlier ADs
-- behind it, and how many steps back the furthest is.
SELECT h.seed AS ad, f.effective_date, f.subject,
       count(*) AS earlier_ads, max(h.distance) AS steps_back, min(h.id) AS oldest
FROM hop(chains, seeds => (SELECT id FROM in_force), steps => 1000) h
JOIN in_force f ON f.id = h.seed
GROUP BY h.seed, f.effective_date, f.subject
ORDER BY earlier_ads DESC, steps_back DESC, ad
LIMIT 25;
