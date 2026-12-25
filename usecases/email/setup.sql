-- The views and property graphs every query uses. {data} is the size's data
-- directory (sample/ for the sample, which is generated).

-- Everyone, with their department, and who emailed whom at least once.
CREATE VIEW people AS FROM '{data}/nodes.parquet';
CREATE VIEW links AS SELECT * FROM '{data}/edges.parquet' WHERE src <> dst;
CREATE PROPERTY GRAPH office
  VERTEX TABLES (people KEY (id))
  EDGE TABLES (links SOURCE KEY (src) REFERENCES people (id)
                     DESTINATION KEY (dst) REFERENCES people (id));

-- Every email with its second, counted from the first. The same people under
-- other numbers: an id here is not an id in `people`, so no department.
-- `sent` is the share of all the emails sent before that second, 0 to 1.
CREATE VIEW senders AS FROM '{data}/timed_nodes.parquet';
CREATE VIEW emails AS
  SELECT src, dst, second, percent_rank() OVER (ORDER BY second) AS sent
  FROM '{data}/timed.parquet';
CREATE PROPERTY GRAPH post
  VERTEX TABLES (senders KEY (id))
  EDGE TABLES (emails SOURCE KEY (src) REFERENCES senders (id)
                      DESTINATION KEY (dst) REFERENCES senders (id));

-- The emails inside each of four departments: four separate graphs in one.
CREATE VIEW inside_emails AS FROM '{data}/inside.parquet';
CREATE PROPERTY GRAPH inside
  EDGE TABLES (inside_emails SOURCE KEY (src) DESTINATION KEY (dst));

-- Chance: 20 copies of `office` rewired at random. In `rewired` everyone keeps
-- how many people they write to and hear from; in `reshuffled`, read without
-- directions, how many colleagues they have. An id is copy * 10000 + the
-- person's, so that each copy is a separate part of one graph.
CREATE VIEW rewired_links AS
  SELECT 1 AS copy, 10000 + src AS src, 10000 + dst AS dst FROM rewire(office, seed => 1)
  UNION ALL SELECT 2 AS copy, 20000 + src AS src, 20000 + dst AS dst FROM rewire(office, seed => 2)
  UNION ALL SELECT 3 AS copy, 30000 + src AS src, 30000 + dst AS dst FROM rewire(office, seed => 3)
  UNION ALL SELECT 4 AS copy, 40000 + src AS src, 40000 + dst AS dst FROM rewire(office, seed => 4)
  UNION ALL SELECT 5 AS copy, 50000 + src AS src, 50000 + dst AS dst FROM rewire(office, seed => 5)
  UNION ALL SELECT 6 AS copy, 60000 + src AS src, 60000 + dst AS dst FROM rewire(office, seed => 6)
  UNION ALL SELECT 7 AS copy, 70000 + src AS src, 70000 + dst AS dst FROM rewire(office, seed => 7)
  UNION ALL SELECT 8 AS copy, 80000 + src AS src, 80000 + dst AS dst FROM rewire(office, seed => 8)
  UNION ALL SELECT 9 AS copy, 90000 + src AS src, 90000 + dst AS dst FROM rewire(office, seed => 9)
  UNION ALL SELECT 10 AS copy, 100000 + src AS src, 100000 + dst AS dst FROM rewire(office, seed => 10)
  UNION ALL SELECT 11 AS copy, 110000 + src AS src, 110000 + dst AS dst FROM rewire(office, seed => 11)
  UNION ALL SELECT 12 AS copy, 120000 + src AS src, 120000 + dst AS dst FROM rewire(office, seed => 12)
  UNION ALL SELECT 13 AS copy, 130000 + src AS src, 130000 + dst AS dst FROM rewire(office, seed => 13)
  UNION ALL SELECT 14 AS copy, 140000 + src AS src, 140000 + dst AS dst FROM rewire(office, seed => 14)
  UNION ALL SELECT 15 AS copy, 150000 + src AS src, 150000 + dst AS dst FROM rewire(office, seed => 15)
  UNION ALL SELECT 16 AS copy, 160000 + src AS src, 160000 + dst AS dst FROM rewire(office, seed => 16)
  UNION ALL SELECT 17 AS copy, 170000 + src AS src, 170000 + dst AS dst FROM rewire(office, seed => 17)
  UNION ALL SELECT 18 AS copy, 180000 + src AS src, 180000 + dst AS dst FROM rewire(office, seed => 18)
  UNION ALL SELECT 19 AS copy, 190000 + src AS src, 190000 + dst AS dst FROM rewire(office, seed => 19)
  UNION ALL SELECT 20 AS copy, 200000 + src AS src, 200000 + dst AS dst FROM rewire(office, seed => 20);
CREATE PROPERTY GRAPH rewired EDGE TABLES (rewired_links SOURCE KEY (src) DESTINATION KEY (dst));
CREATE VIEW reshuffled_links AS
  SELECT 1 AS copy, 10000 + src AS src, 10000 + dst AS dst FROM rewire(office, direction => 'both', seed => 1)
  UNION ALL SELECT 2 AS copy, 20000 + src AS src, 20000 + dst AS dst FROM rewire(office, direction => 'both', seed => 2)
  UNION ALL SELECT 3 AS copy, 30000 + src AS src, 30000 + dst AS dst FROM rewire(office, direction => 'both', seed => 3)
  UNION ALL SELECT 4 AS copy, 40000 + src AS src, 40000 + dst AS dst FROM rewire(office, direction => 'both', seed => 4)
  UNION ALL SELECT 5 AS copy, 50000 + src AS src, 50000 + dst AS dst FROM rewire(office, direction => 'both', seed => 5)
  UNION ALL SELECT 6 AS copy, 60000 + src AS src, 60000 + dst AS dst FROM rewire(office, direction => 'both', seed => 6)
  UNION ALL SELECT 7 AS copy, 70000 + src AS src, 70000 + dst AS dst FROM rewire(office, direction => 'both', seed => 7)
  UNION ALL SELECT 8 AS copy, 80000 + src AS src, 80000 + dst AS dst FROM rewire(office, direction => 'both', seed => 8)
  UNION ALL SELECT 9 AS copy, 90000 + src AS src, 90000 + dst AS dst FROM rewire(office, direction => 'both', seed => 9)
  UNION ALL SELECT 10 AS copy, 100000 + src AS src, 100000 + dst AS dst FROM rewire(office, direction => 'both', seed => 10)
  UNION ALL SELECT 11 AS copy, 110000 + src AS src, 110000 + dst AS dst FROM rewire(office, direction => 'both', seed => 11)
  UNION ALL SELECT 12 AS copy, 120000 + src AS src, 120000 + dst AS dst FROM rewire(office, direction => 'both', seed => 12)
  UNION ALL SELECT 13 AS copy, 130000 + src AS src, 130000 + dst AS dst FROM rewire(office, direction => 'both', seed => 13)
  UNION ALL SELECT 14 AS copy, 140000 + src AS src, 140000 + dst AS dst FROM rewire(office, direction => 'both', seed => 14)
  UNION ALL SELECT 15 AS copy, 150000 + src AS src, 150000 + dst AS dst FROM rewire(office, direction => 'both', seed => 15)
  UNION ALL SELECT 16 AS copy, 160000 + src AS src, 160000 + dst AS dst FROM rewire(office, direction => 'both', seed => 16)
  UNION ALL SELECT 17 AS copy, 170000 + src AS src, 170000 + dst AS dst FROM rewire(office, direction => 'both', seed => 17)
  UNION ALL SELECT 18 AS copy, 180000 + src AS src, 180000 + dst AS dst FROM rewire(office, direction => 'both', seed => 18)
  UNION ALL SELECT 19 AS copy, 190000 + src AS src, 190000 + dst AS dst FROM rewire(office, direction => 'both', seed => 19)
  UNION ALL SELECT 20 AS copy, 200000 + src AS src, 200000 + dst AS dst FROM rewire(office, direction => 'both', seed => 20);
CREATE PROPERTY GRAPH reshuffled EDGE TABLES (reshuffled_links SOURCE KEY (src) DESTINATION KEY (dst));
