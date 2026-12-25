-- Question: which superseded ADs stand behind the ones in force on that fleet?
-- Work done under an earlier AD is often credited in the one that replaced
-- it, so these are the numbers to look for in old maintenance records.
-- per_seed => false makes the whole set of ADs one source: each earlier AD
-- once, with the nearest AD in force that leads back to it.
WITH on_fleet AS (
  SELECT DISTINCT t.src AS id
  FROM operated_by o
  JOIN registered_as r ON r.src = o.src
  JOIN applies_to t ON t.dst = r.dst
  JOIN in_force f ON f.id = t.src
  WHERE o.dst IN (SELECT id FROM chosen_operator)
)
SELECT h.id AS earlier_ad, h.seed AS now_covered_by, h.distance AS steps_back, ad.subject
FROM hop(chains, seeds => (SELECT id FROM on_fleet), steps => 1000, per_seed => false) h
JOIN ad ON ad.id = h.id
ORDER BY earlier_ad;
