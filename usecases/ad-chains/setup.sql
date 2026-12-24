-- Four kinds of node and four kinds of edge, in one property graph:
--   ad -[supersedes]-> ad            the newer directive to the one it replaced
--   ad -[applies_to]-> model
--   aircraft -[registered_as]-> model
--   aircraft -[operated_by]-> operator   registered owners that are organizations
-- {data} is the size's data directory. sample/ is made up: see README.md.
CREATE VIEW ad AS FROM '{data}/ads.parquet';
CREATE VIEW model AS FROM '{data}/models.parquet';
CREATE VIEW aircraft AS FROM '{data}/aircraft.parquet';
CREATE VIEW operator AS FROM '{data}/operators.parquet';
CREATE VIEW supersedes AS FROM '{data}/supersedes.parquet';
CREATE VIEW applies_to AS FROM '{data}/applies_to.parquet';
CREATE VIEW registered_as AS FROM '{data}/registered_as.parquet';
CREATE VIEW operated_by AS FROM '{data}/operated_by.parquet';

CREATE PROPERTY GRAPH fleet
  VERTEX TABLES (ad KEY (id), model KEY (id), aircraft KEY (id), operator KEY (id))
  EDGE TABLES (
    supersedes SOURCE KEY (src) REFERENCES ad (id) DESTINATION KEY (dst) REFERENCES ad (id),
    applies_to SOURCE KEY (src) REFERENCES ad (id) DESTINATION KEY (dst) REFERENCES model (id),
    registered_as SOURCE KEY (src) REFERENCES aircraft (id) DESTINATION KEY (dst) REFERENCES model (id),
    operated_by SOURCE KEY (src) REFERENCES aircraft (id) DESTINATION KEY (dst) REFERENCES operator (id)
  );

-- The chains alone.
CREATE PROPERTY GRAPH chains
  VERTEX TABLES (ad KEY (id))
  EDGE TABLES (supersedes SOURCE KEY (src) REFERENCES ad (id)
                          DESTINATION KEY (dst) REFERENCES ad (id));

-- ADs and models as a two-mode graph, and the ADs that share a model as
-- edges between ADs, weighted by the share of their models they have in common.
CREATE PROPERTY GRAPH applicability
  EDGE TABLES (applies_to SOURCE KEY (src) DESTINATION KEY (dst));
CREATE VIEW shares_model AS
  SELECT src, dst, weight, shared FROM bipartite_projection(applicability, metric => 'jaccard');
CREATE PROPERTY GRAPH related
  EDGE TABLES (shares_model SOURCE KEY (src) DESTINATION KEY (dst));

-- In force: in the data, and superseded by nothing. An AD that is only
-- mentioned by another (in_data is false) is left out: its text is not here.
CREATE VIEW in_force AS
  SELECT id, effective_date, subject FROM ad
  WHERE in_data AND id NOT IN (SELECT dst FROM supersedes);

-- What questions 3, 4, 5 and 6 are asked about. By rule, so that they run on
-- any size: the AD in force with the most ADs behind it, and the organization
-- with the most aircraft. Put your own here, as in
--   CREATE VIEW chosen_operator AS SELECT 'IMAGINARY AIR LINES' AS id;
CREATE VIEW chosen_ad AS
  SELECT seed AS id FROM hop(chains, seeds => (SELECT id FROM in_force), steps => 1000)
  GROUP BY seed ORDER BY count(*) DESC, seed LIMIT 1;
CREATE VIEW chosen_operator AS
  SELECT dst AS id FROM operated_by GROUP BY dst ORDER BY count(*) DESC, dst LIMIT 1;
