-- How big was the network at each cut, and what share of its follows were returned?
SELECT s.cut, s.accounts, s.follows, round(1.0 * s.follows / s.accounts, 2) AS follows_per_account,
       round(r.reciprocity, 4) AS returned
FROM (SELECT f.cut, f.follows, n.accounts
      FROM (SELECT cut, count(*) AS follows FROM follows_by_cut GROUP BY cut) f
      JOIN (SELECT cut, count(*) AS accounts FROM degree(by_cut, partition => cut)
            GROUP BY cut) n ON n.cut = f.cut) s
JOIN reciprocity(by_cut, partition => cut) r ON r.cut = s.cut
ORDER BY s.cut;
