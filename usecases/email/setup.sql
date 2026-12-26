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
-- person's, so that each copy is a separate part of one graph. Copy i is the
-- graph that seed i gives on its own.
CREATE VIEW rewired_links AS
  SELECT copy, copy * 10000 + src AS src, copy * 10000 + dst AS dst
  FROM rewire(office, copies => 20, seed => 1);
CREATE PROPERTY GRAPH rewired EDGE TABLES (rewired_links SOURCE KEY (src) DESTINATION KEY (dst));
CREATE VIEW reshuffled_links AS
  SELECT copy, copy * 10000 + src AS src, copy * 10000 + dst AS dst
  FROM rewire(office, direction => 'both', copies => 20, seed => 1);
CREATE PROPERTY GRAPH reshuffled EDGE TABLES (reshuffled_links SOURCE KEY (src) DESTINATION KEY (dst));
