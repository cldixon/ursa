-- Question: serde_json has a denial-of-service advisory (RUSTSEC-2026-0650,
-- fixed in 1.0.157). How many crates does it reach, hop by hop?
-- naive: every crate that depends on serde_json at any depth, whatever the
-- version. exposed: only crates whose requirement resolves to an affected
-- version (hop 1), and the crates that depend on those (hops 2 and on).
-- per_seed => false searches from all of hop 1 at once and leaves its crates
-- out, so each crate is counted once, at its fewest hops.
-- Each with and without optional dependencies. The last row (hop NULL) is
-- the total.
WITH target AS (SELECT id FROM crates WHERE name = 'serde_json'),
direct_all AS (
  SELECT DISTINCT src AS id FROM exposures WHERE advisory = 'RUSTSEC-2026-0650'
), direct_required AS (
  SELECT DISTINCT e.src AS id FROM exposures e
  JOIN required_deps d ON d.src = e.src AND d.dst = e.dst
  WHERE e.advisory = 'RUSTSEC-2026-0650'
), naive_all AS (
  SELECT id, distance FROM hop(deps, seeds => (SELECT id FROM target), steps => 1000, direction => 'in')
), naive_required AS (
  SELECT id, distance FROM hop(required, seeds => (SELECT id FROM target), steps => 1000, direction => 'in')
), exposed_all AS (
  SELECT id, 1 AS distance FROM direct_all
  UNION ALL
  SELECT id, distance + 1 FROM hop(deps, seeds => (SELECT id FROM direct_all), steps => 1000, direction => 'in', per_seed => false)
), exposed_required AS (
  SELECT id, 1 AS distance FROM direct_required
  UNION ALL
  SELECT id, distance + 1 FROM hop(required, seeds => (SELECT id FROM direct_required), steps => 1000, direction => 'in', per_seed => false)
), hops AS (
  SELECT distance FROM naive_all UNION SELECT distance FROM exposed_all
)
SELECT h.distance AS hop,
       (SELECT count(*) FROM naive_all n WHERE n.distance = h.distance) AS naive,
       (SELECT count(*) FROM naive_required n WHERE n.distance = h.distance) AS naive_required,
       (SELECT count(*) FROM exposed_all x WHERE x.distance = h.distance) AS exposed,
       (SELECT count(*) FROM exposed_required x WHERE x.distance = h.distance) AS exposed_required
FROM hops h
UNION ALL
SELECT NULL, (SELECT count(*) FROM naive_all), (SELECT count(*) FROM naive_required),
       (SELECT count(*) FROM exposed_all), (SELECT count(*) FROM exposed_required)
ORDER BY hop NULLS LAST;
