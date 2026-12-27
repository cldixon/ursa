-- Which shapes of three accounts are there more of than chance would give?
-- Chance is a random network in which every account makes and gets as many
-- follows as it really does (rewire). The first digits of a triad's name count
-- its mutual, one-way and absent pairs. Triads with an unconnected account
-- are left out.
CREATE OR REPLACE VIEW shuffled_follows AS SELECT * FROM rewire(bsky, seed => 1);
CREATE OR REPLACE PROPERTY GRAPH shuffled
  VERTEX TABLES (accounts)
  EDGE TABLES (shuffled_follows SOURCE KEY (src) REFERENCES accounts (id)
                                DESTINATION KEY (dst) REFERENCES accounts (id));
SELECT r.triad, r.triads, s.triads AS by_chance,
       round(1.0 * r.triads / nullif(s.triads, 0), 3) AS times_chance
FROM triad_census(bsky) r JOIN triad_census(shuffled) s ON s.triad = r.triad
WHERE r.triad NOT IN ('003', '012', '102')
ORDER BY r.triad;
