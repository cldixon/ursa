-- Question: how deep do required dependencies go? The longest chain in which
-- every crate has to be built before the next.
-- longest_path needs a graph without cycles, and crates can require each
-- other in a circle (through different releases), so the edges inside a
-- strong component are left out. direction => 'in' starts at the bottom of
-- the chain: step 1 is what a rebuild starts from.
WITH circles AS (
  SELECT * FROM connected_components(required, mode => 'strong')
)
SELECT p.step + 1 AS step, d.name AS crate, d.version, c.name AS then_builds
FROM longest_path(required, direction => 'in',
                  exclude_edges => (SELECT r.src, r.dst FROM required_deps r
                                    JOIN circles a ON a.id = r.src
                                    JOIN circles b ON b.id = r.dst
                                    WHERE a.connected_components = b.connected_components)) p
JOIN crates d ON d.id = p.src
JOIN crates c ON c.id = p.dst
ORDER BY p.step;
