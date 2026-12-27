-- Who follows whom: one row per pair, with the first day of the follow. {data}
-- is the size's data directory; sample/ is a GENERATED network, not Bluesky's.
CREATE VIEW accounts AS FROM '{data}/nodes.parquet';
CREATE VIEW follows AS FROM '{data}/edges.parquet';
CREATE PROPERTY GRAPH bsky
  VERTEX TABLES (accounts)
  EDGE TABLES (follows SOURCE KEY (src) REFERENCES accounts (id)
                       DESTINATION KEY (dst) REFERENCES accounts (id));

-- The network as it was at each cut: the follows before that day, so a follow
-- is in every later cut too. An algorithm runs once per cut with
-- `partition => cut`, over the accounts that had a follow by then. There is
-- no date of an unfollow, so these are the follows that lasted.
CREATE VIEW follows_by_cut AS
SELECT c.cut, f.src, f.dst
FROM follows f JOIN '{data}/cuts.parquet' c ON f.followed < c.cut;
CREATE PROPERTY GRAPH by_cut
  EDGE TABLES (follows_by_cut SOURCE KEY (src) DESTINATION KEY (dst));

-- Communities at each cut, numbered from 1 by size within the cut. Only those
-- with at least 1% of the cut's accounts are kept.
CREATE VIEW communities AS
SELECT cut, id, accounts,
       dense_rank() OVER (PARTITION BY cut ORDER BY accounts DESC, first_id) AS community
FROM (SELECT cut, id, count(*) OVER (PARTITION BY cut, leiden) AS accounts,
             min(id) OVER (PARTITION BY cut, leiden) AS first_id,
             count(*) OVER (PARTITION BY cut) AS everyone
      FROM leiden(by_cut, seed => 1, partition => cut)) found
WHERE accounts * 100 >= everyone;

-- The same for the whole size, without the earlier cuts.
CREATE VIEW communities_now AS
SELECT id, accounts, dense_rank() OVER (ORDER BY accounts DESC, first_id) AS community
FROM (SELECT id, count(*) OVER (PARTITION BY leiden) AS accounts,
             min(id) OVER (PARTITION BY leiden) AS first_id, count(*) OVER () AS everyone
      FROM leiden(bsky, seed => 1)) found
WHERE accounts * 100 >= everyone;
