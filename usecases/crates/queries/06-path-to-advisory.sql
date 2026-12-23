-- Question: the most depended-on crate that the serde_json advisory reaches
-- (RUSTSEC-2026-0650, through required dependencies): how does it get there?
-- shortest_path over required dependencies, with every edge into serde_json
-- that resolves to a fixed release left out (exclude_edges), so the path
-- ends on a requirement that pins an affected version.
WITH direct AS (
  SELECT DISTINCT e.src AS id FROM exposures e
  JOIN required_deps d ON d.src = e.src AND d.dst = e.dst
  WHERE e.advisory = 'RUSTSEC-2026-0650'
), exposed AS (
  SELECT id FROM direct
  UNION
  SELECT id FROM hop(required, seeds => (SELECT id FROM direct), steps => 1000, direction => 'in')
), start AS (
  SELECT x.id FROM exposed x
  JOIN degree(deps, direction => 'in') d ON d.id = x.id
  JOIN crates c ON c.id = x.id
  ORDER BY d.degree DESC, c.name LIMIT 1
), target AS (SELECT id FROM crates WHERE name = 'serde_json')
SELECT p.step + 1 AS step, s.name AS crate, s.version, t.name AS depends_on,
       r.req, r.resolved
FROM shortest_path(required,
                   source => (SELECT id FROM start),
                   target => (SELECT id FROM target),
                   exclude_edges => (SELECT src, dst FROM required_deps
                                     WHERE dst = (SELECT id FROM target)
                                       AND src NOT IN (SELECT id FROM direct))) p
JOIN crates s ON s.id = p.src
JOIN crates t ON t.id = p.dst
JOIN depends_on r ON r.src = p.src AND r.dst = p.dst
ORDER BY p.step;
