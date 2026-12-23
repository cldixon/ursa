-- Question: when a fix exists, what holds a crate on an affected version?
-- Under fresh resolution cargo already picks the newest release a requirement
-- allows, so an exposed crate is one whose requirement stops short of the
-- fix. The shape of the requirement says how: an exact pin (=1.0.140), an
-- upper bound (<1.0.150), a tilde (~1.0.100), or a caret on an older release
-- line (zip = "0.6" when the fix is in 9.x: a semver-breaking upgrade).
-- Over every vulnerability with a fixed release, required dependencies only.
WITH exposed AS (
  SELECT e.advisory, e.src, e.dst, e.resolved, d.req, c.version AS latest
  FROM exposures e
  JOIN active_advisories a USING (advisory)
  JOIN required_deps d ON d.src = e.src AND d.dst = e.dst
  JOIN crates c ON c.id = e.dst
  WHERE a.kind = 'vulnerability' AND e.fix_exists
), shaped AS (
  SELECT *, CASE
      WHEN req LIKE '=%' THEN 'exact pin (=)'
      WHEN req LIKE '%<%' THEN 'upper bound (<)'
      WHEN req LIKE '~%' THEN 'tilde (~)'
      WHEN (CASE WHEN resolved LIKE '0.%' THEN split_part(resolved, '.', 2) ELSE split_part(resolved, '.', 1) END)
           <> (CASE WHEN latest LIKE '0.%' THEN split_part(latest, '.', 2) ELSE split_part(latest, '.', 1) END)
           OR (resolved LIKE '0.%') <> (latest LIKE '0.%')
        THEN 'older release line (^)'
      ELSE 'other' END AS shape
  FROM exposed
)
SELECT shape, count(*) AS exposures, count(DISTINCT src) AS crates,
       count(DISTINCT advisory) AS advisories
FROM shaped
GROUP BY shape
ORDER BY exposures DESC, shape;
