-- Crates are nodes; an edge runs from a crate to each crate its latest release
-- depends on (normal and build dependencies; dev dependencies left out).
-- {data} is the size's data directory: sample/ is the 3,000 most depended-on
-- crates, mid is all of crates.io.
CREATE VIEW crates AS FROM '{data}/nodes.parquet';
CREATE VIEW depends_on AS FROM '{data}/edges.parquet';
CREATE PROPERTY GRAPH deps
  VERTEX TABLES (crates)
  EDGE TABLES (depends_on SOURCE KEY (src) REFERENCES crates (id)
                          DESTINATION KEY (dst) REFERENCES crates (id));

-- The same graph without optional dependencies: what every build pulls in,
-- whatever features it turns on.
CREATE VIEW required_deps AS SELECT * FROM depends_on WHERE NOT optional;
CREATE PROPERTY GRAPH required
  VERTEX TABLES (crates)
  EDGE TABLES (required_deps SOURCE KEY (src) REFERENCES crates (id)
                             DESTINATION KEY (dst) REFERENCES crates (id));

-- RustSec advisories on crates.io crates. kind is 'vulnerability', or the
-- informational kinds: 'unmaintained', 'unsound', 'notice'.
CREATE VIEW advisories AS FROM '{data}/advisories.parquet';
CREATE VIEW active_advisories AS SELECT * FROM advisories WHERE NOT withdrawn;

-- One row per advisory and dependency edge whose resolved version (the
-- newest release that meets the requirement) the advisory affects: the
-- dependent is exposed directly. fix_exists: some live release is not
-- affected. Resolution already picks the newest release the requirement
-- allows, so when a fix exists the dependent has to change its requirement.
CREATE VIEW exposures AS FROM '{data}/exposures.parquet';
