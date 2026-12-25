-- The snb property graph for DuckPGQ, over DuckDB tables made from the same
-- Parquet files ({data} is the size's directory). A many-to-one relationship
-- gets an edge table of its own, where Ursa reads the node table's column.
SET active_grammar_extensions = ['duckpgq'];
CREATE TABLE person AS FROM '{data}/person.parquet';
CREATE TABLE message AS FROM '{data}/message.parquet';
CREATE TABLE forum AS FROM '{data}/forum.parquet';
CREATE TABLE tag AS FROM '{data}/tag.parquet';
CREATE TABLE tagclass AS FROM '{data}/tagclass.parquet';
CREATE TABLE place AS FROM '{data}/place.parquet';
CREATE TABLE organisation AS FROM '{data}/organisation.parquet';
CREATE TABLE knows AS FROM '{data}/knows.parquet';
CREATE TABLE likes AS FROM '{data}/likes.parquet';
CREATE TABLE has_member AS FROM '{data}/has_member.parquet';
CREATE TABLE has_tag AS FROM '{data}/has_tag.parquet';
CREATE TABLE has_interest AS FROM '{data}/has_interest.parquet';
CREATE TABLE study_at AS FROM '{data}/study_at.parquet';
CREATE TABLE work_at AS FROM '{data}/work_at.parquet';
CREATE TABLE params AS FROM '{data}/params.parquet';
CREATE TABLE has_creator AS SELECT id AS src, creator_id AS dst FROM message;
CREATE TABLE posted_in AS SELECT id AS src, forum_id AS dst FROM message WHERE forum_id IS NOT NULL;
CREATE TABLE reply_of AS SELECT id AS src, reply_of AS dst FROM message WHERE reply_of IS NOT NULL;
CREATE TABLE sent_from AS SELECT id AS src, country_id AS dst FROM message;
CREATE TABLE has_moderator AS SELECT id AS src, moderator_id AS dst FROM forum WHERE moderator_id IS NOT NULL;
CREATE TABLE lives_in AS SELECT id AS src, city_id AS dst FROM person;
CREATE TABLE based_in AS SELECT id AS src, place_id AS dst FROM organisation;
CREATE TABLE part_of AS SELECT id AS src, part_of AS dst FROM place WHERE part_of IS NOT NULL;
CREATE TABLE has_type AS SELECT id AS src, class_id AS dst FROM tag;
CREATE TABLE subclass_of AS SELECT id AS src, parent_id AS dst FROM tagclass WHERE parent_id IS NOT NULL;
CREATE PROPERTY GRAPH snb
VERTEX TABLES (person, message, forum, tag, tagclass, place, organisation)
EDGE TABLES (
  knows SOURCE KEY (src) REFERENCES person (id) DESTINATION KEY (dst) REFERENCES person (id),
  likes SOURCE KEY (person_id) REFERENCES person (id) DESTINATION KEY (message_id) REFERENCES message (id),
  has_member SOURCE KEY (forum_id) REFERENCES forum (id) DESTINATION KEY (person_id) REFERENCES person (id),
  has_tag SOURCE KEY (message_id) REFERENCES message (id) DESTINATION KEY (tag_id) REFERENCES tag (id),
  has_interest SOURCE KEY (person_id) REFERENCES person (id) DESTINATION KEY (tag_id) REFERENCES tag (id),
  study_at SOURCE KEY (person_id) REFERENCES person (id) DESTINATION KEY (organisation_id) REFERENCES organisation (id),
  work_at SOURCE KEY (person_id) REFERENCES person (id) DESTINATION KEY (organisation_id) REFERENCES organisation (id),
  has_creator SOURCE KEY (src) REFERENCES message (id) DESTINATION KEY (dst) REFERENCES person (id),
  posted_in SOURCE KEY (src) REFERENCES message (id) DESTINATION KEY (dst) REFERENCES forum (id),
  reply_of SOURCE KEY (src) REFERENCES message (id) DESTINATION KEY (dst) REFERENCES message (id),
  sent_from SOURCE KEY (src) REFERENCES message (id) DESTINATION KEY (dst) REFERENCES place (id),
  has_moderator SOURCE KEY (src) REFERENCES forum (id) DESTINATION KEY (dst) REFERENCES person (id),
  lives_in SOURCE KEY (src) REFERENCES person (id) DESTINATION KEY (dst) REFERENCES place (id),
  based_in SOURCE KEY (src) REFERENCES organisation (id) DESTINATION KEY (dst) REFERENCES place (id),
  part_of SOURCE KEY (src) REFERENCES place (id) DESTINATION KEY (dst) REFERENCES place (id),
  has_type SOURCE KEY (src) REFERENCES tag (id) DESTINATION KEY (dst) REFERENCES tagclass (id),
  subclass_of SOURCE KEY (src) REFERENCES tagclass (id) DESTINATION KEY (dst) REFERENCES tagclass (id)
);
