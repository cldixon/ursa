-- Which shapes do three people's emails make, and which more often than chance?
-- Every shape of three linked people, by its MAN name: pairs who write both ways, one way, and not at all.
-- Chance is the mean of the 20 rewired copies, which keep each person's counts but break up the answered pairs.
WITH o AS (SELECT * FROM triad_census(office)), c AS (SELECT * FROM triad_census(rewired))
SELECT o.triad, CAST(substr(o.triad, 1, 1) AS BIGINT) AS both_ways, CAST(substr(o.triad, 2, 1) AS BIGINT) AS one_way,
       CAST(substr(o.triad, 3, 1) AS BIGINT) AS silent, o.triads AS office, c.triads / 20.0 AS chance_mean,
       round(o.triads / nullif(c.triads / 20.0, 0), 2) AS times_chance
FROM o JOIN c ON c.triad = o.triad
WHERE o.triad NOT IN ('003', '012', '102')  -- a person apart: the copies would mix
ORDER BY o.triad;
