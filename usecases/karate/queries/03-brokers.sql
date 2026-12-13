-- Question: who holds the club together?
-- Betweenness counts the shortest paths between other members that run
-- through a member; an articulation point is a member whose leaving splits the
-- club, and `stranded` counts who would be cut off from the largest piece.
SELECT m.id, m.club, round(b.betweenness, 4) AS betweenness,
       a.articulation_point, a.pieces, a.stranded
FROM betweenness(club, direction => 'both') b
JOIN articulation_points(club) a USING (id)
JOIN members m USING (id)
ORDER BY b.betweenness DESC, m.id
LIMIT 6;
