-- LDBC SNB Interactive v1 datagen output, serializer "csv_merge_foreign"
-- (CsvMergeForeign): static/ and dynamic/, one file per entity and partition
-- (person_0_0.csv, person_1_0.csv, ...), foreign keys merged into the entity
-- files. {src} is the directory that holds static/ and dynamic/. This is the
-- layout of the official test data (the sample) and of the pre-generated v1
-- sets at every scale factor.
--
-- Every file is read without its header, as strings, by position: some headers
-- repeat a name (Person.id|Person.id), and each partition has its own. The
-- WHERE drops the header rows. LDBC's files have no quoting, so the quote
-- character is one that cannot occur in them.
CREATE VIEW raw_person AS
  SELECT column0 AS id, column1 AS first_name, column2 AS last_name, column3 AS gender,
         column4 AS birthday, column5 AS created, column6 AS ip, column7 AS browser,
         column8 AS city_id
  FROM read_csv('{src}/dynamic/person_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'id';
CREATE VIEW raw_email AS
  SELECT column0 AS person_id, column1 AS email
  FROM read_csv('{src}/dynamic/person_email_emailaddress_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'Person.id';
CREATE VIEW raw_speaks AS
  SELECT column0 AS person_id, column1 AS language
  FROM read_csv('{src}/dynamic/person_speaks_language_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'Person.id';
CREATE VIEW raw_person_lists AS
  SELECT p.id, s.languages, e.emails
  FROM raw_person p
  LEFT JOIN (SELECT person_id, string_agg(language, ';' ORDER BY language) AS languages
             FROM raw_speaks GROUP BY person_id) s ON s.person_id = p.id
  LEFT JOIN (SELECT person_id, string_agg(email, ';' ORDER BY email) AS emails
             FROM raw_email GROUP BY person_id) e ON e.person_id = p.id;
CREATE VIEW raw_knows AS
  SELECT column0 AS a, column1 AS b, column2 AS created
  FROM read_csv('{src}/dynamic/person_knows_person_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'Person.id';
CREATE VIEW raw_post AS
  SELECT column00 AS id, column01 AS image_file, column02 AS created, column03 AS ip,
         column04 AS browser, column05 AS language, column06 AS content, column07 AS length,
         column08 AS creator_id, column09 AS forum_id, column10 AS country_id
  FROM read_csv('{src}/dynamic/post_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column00 <> 'id';
CREATE VIEW raw_comment AS
  SELECT column0 AS id, column1 AS created, column2 AS ip, column3 AS browser,
         column4 AS content, column5 AS length, column6 AS creator_id, column7 AS country_id,
         column8 AS reply_of_post, column9 AS reply_of_comment
  FROM read_csv('{src}/dynamic/comment_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'id';
CREATE VIEW raw_forum AS
  SELECT column0 AS id, column1 AS title, column2 AS created, column3 AS moderator_id
  FROM read_csv('{src}/dynamic/forum_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'id';
CREATE VIEW raw_member AS
  SELECT column0 AS forum_id, column1 AS person_id, column2 AS joined
  FROM read_csv('{src}/dynamic/forum_hasMember_person_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'Forum.id';
CREATE VIEW raw_likes AS
  SELECT column0 AS person_id, column1 AS message_id, column2 AS created
  FROM read_csv(['{src}/dynamic/person_likes_post_[0-9]*.csv', '{src}/dynamic/person_likes_comment_[0-9]*.csv'],
                header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'Person.id';
CREATE VIEW raw_message_tag AS
  SELECT column0 AS message_id, column1 AS tag_id
  FROM read_csv(['{src}/dynamic/post_hasTag_tag_[0-9]*.csv', '{src}/dynamic/comment_hasTag_tag_[0-9]*.csv'],
                header => false, delim => '|', quote => '{q}')
  WHERE column0 NOT IN ('Post.id', 'Comment.id');
CREATE VIEW raw_interest AS
  SELECT column0 AS person_id, column1 AS tag_id
  FROM read_csv('{src}/dynamic/person_hasInterest_tag_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'Person.id';
CREATE VIEW raw_study AS
  SELECT column0 AS person_id, column1 AS organisation_id, column2 AS class_year
  FROM read_csv('{src}/dynamic/person_studyAt_organisation_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'Person.id';
CREATE VIEW raw_work AS
  SELECT column0 AS person_id, column1 AS organisation_id, column2 AS work_from
  FROM read_csv('{src}/dynamic/person_workAt_organisation_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'Person.id';
CREATE VIEW raw_place AS
  SELECT column0 AS id, column1 AS name, column3 AS type, column4 AS part_of
  FROM read_csv('{src}/static/place_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'id';
CREATE VIEW raw_organisation AS
  SELECT column0 AS id, column1 AS type, column2 AS name, column4 AS place_id
  FROM read_csv('{src}/static/organisation_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'id';
CREATE VIEW raw_tag AS
  SELECT column0 AS id, column1 AS name, column3 AS class_id
  FROM read_csv('{src}/static/tag_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'id';
CREATE VIEW raw_tagclass AS
  SELECT column0 AS id, column1 AS name, column3 AS parent_id
  FROM read_csv('{src}/static/tagclass_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'id';
