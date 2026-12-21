-- Question: of the vulnerabilities RustSec lists, which reach the most crates
-- today, version by version?
-- A crate is exposed when a required (non-optional) dependency resolves to a
-- version the advisory affects; then every crate that requires it, at any
-- depth, is exposed too. direct counts the first kind, reach both. fixed:
-- whether the crate's own latest release is past the advisory.
WITH seeds AS (
  SELECT DISTINCT e.advisory, e.src AS id
  FROM exposures e
  JOIN active_advisories a USING (advisory)
  JOIN required_deps d ON d.src = e.src AND d.dst = e.dst
  WHERE a.kind = 'vulnerability'
), reach AS (
  SELECT advisory, id FROM seeds
  UNION
  SELECT s.advisory, h.id
  FROM hop(required, seeds => (SELECT DISTINCT id FROM seeds), steps => 1000, direction => 'in') h
  JOIN seeds s ON s.id = h.seed
), counted AS (
  SELECT advisory, count(*) AS reach FROM reach GROUP BY advisory
), direct AS (
  SELECT advisory, count(*) AS direct FROM seeds GROUP BY advisory
)
SELECT a.advisory, a.package, a.date, NOT a.latest_affected AS fixed,
       d.direct, c.reach, a.title
FROM counted c
JOIN direct d USING (advisory)
JOIN active_advisories a USING (advisory)
ORDER BY c.reach DESC, a.advisory
LIMIT 12;
