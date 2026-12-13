-- Question: could the friendships alone have predicted how the club split?
-- Louvain finds groups from the edges only; the faction each member joined
-- after the split is never shown to it. Each group, with how many of its
-- members went each way. seed => 1 makes the groups the same on every run.
SELECT l.louvain AS grp,
       count(*) AS members,
       count(*) FILTER (WHERE m.club = 'Mr. Hi') AS mr_hi,
       count(*) FILTER (WHERE m.club = 'Officer') AS officer
FROM louvain(club, seed => 1) l
JOIN members m USING (id)
GROUP BY l.louvain
ORDER BY l.louvain;
