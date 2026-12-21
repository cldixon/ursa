-- Question: which crates are chokepoints: few crates name them, but a large
-- share of dependency chains run through them?
-- Directed betweenness over required dependencies (estimated from 1% of the
-- crates as sources, seed 1): how many dependency chains pass through a
-- crate. Beside it, its direct dependents. A crate with high betweenness
-- and few direct dependents is one most users never chose.
SELECT c.name, c.version, round(b.betweenness) AS betweenness,
       d.degree AS dependents
FROM betweenness(required, direction => 'out', sample => 0.01, seed => 1) b
JOIN crates c ON c.id = b.id
JOIN degree(deps, direction => 'in') d ON d.id = b.id
ORDER BY b.betweenness DESC, c.name
LIMIT 12;
