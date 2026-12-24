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
  SELECT column_1 AS id, column_2 AS first_name, column_3 AS last_name, column_4 AS gender,
         column_5 AS birthday, column_6 AS created, column_7 AS ip, column_8 AS browser,
         column_9 AS city_id
  FROM read_csv('{src}/dynamic/person_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'id';
CREATE VIEW raw_email AS
  SELECT column_1 AS person_id, column_2 AS email
  FROM read_csv('{src}/dynamic/person_email_emailaddress_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'Person.id';
CREATE VIEW raw_speaks AS
  SELECT column_1 AS person_id, column_2 AS language
  FROM read_csv('{src}/dynamic/person_speaks_language_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'Person.id';
CREATE VIEW raw_person_lists AS
  SELECT p.id, s.languages, e.emails
  FROM raw_person p
  LEFT JOIN (SELECT person_id, string_agg(language, ';' ORDER BY language) AS languages
             FROM raw_speaks GROUP BY person_id) s ON s.person_id = p.id
  LEFT JOIN (SELECT person_id, string_agg(email, ';' ORDER BY email) AS emails
             FROM raw_email GROUP BY person_id) e ON e.person_id = p.id;
CREATE VIEW raw_knows AS
  SELECT column_1 AS a, column_2 AS b, column_3 AS created
  FROM read_csv('{src}/dynamic/person_knows_person_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'Person.id';
CREATE VIEW raw_post AS
  SELECT column_1 AS id, column_2 AS image_file, column_3 AS created, column_4 AS ip,
         column_5 AS browser, column_6 AS language, column_7 AS content, column_8 AS length,
         column_9 AS creator_id, column_10 AS forum_id, column_11 AS country_id
  FROM read_csv('{src}/dynamic/post_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'id';
CREATE VIEW raw_comment AS
  SELECT column_1 AS id, column_2 AS created, column_3 AS ip, column_4 AS browser,
         column_5 AS content, column_6 AS length, column_7 AS creator_id, column_8 AS country_id,
         column_9 AS reply_of_post, column_10 AS reply_of_comment
  FROM read_csv('{src}/dynamic/comment_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'id';
CREATE VIEW raw_forum AS
  SELECT column_1 AS id, column_2 AS title, column_3 AS created, column_4 AS moderator_id
  FROM read_csv('{src}/dynamic/forum_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'id';
CREATE VIEW raw_member AS
  SELECT column_1 AS forum_id, column_2 AS person_id, column_3 AS joined
  FROM read_csv('{src}/dynamic/forum_hasMember_person_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'Forum.id';
CREATE VIEW raw_likes AS
  SELECT column_1 AS person_id, column_2 AS message_id, column_3 AS created
  FROM read_csv(['{src}/dynamic/person_likes_post_[0-9]*.csv', '{src}/dynamic/person_likes_comment_[0-9]*.csv'],
                header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'Person.id';
CREATE VIEW raw_message_tag AS
  SELECT column_1 AS message_id, column_2 AS tag_id
  FROM read_csv(['{src}/dynamic/post_hasTag_tag_[0-9]*.csv', '{src}/dynamic/comment_hasTag_tag_[0-9]*.csv'],
                header => false, delim => '|', quote => '{q}')
  WHERE column_1 NOT IN ('Post.id', 'Comment.id');
CREATE VIEW raw_interest AS
  SELECT column_1 AS person_id, column_2 AS tag_id
  FROM read_csv('{src}/dynamic/person_hasInterest_tag_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'Person.id';
CREATE VIEW raw_study AS
  SELECT column_1 AS person_id, column_2 AS organisation_id, column_3 AS class_year
  FROM read_csv('{src}/dynamic/person_studyAt_organisation_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'Person.id';
CREATE VIEW raw_work AS
  SELECT column_1 AS person_id, column_2 AS organisation_id, column_3 AS work_from
  FROM read_csv('{src}/dynamic/person_workAt_organisation_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'Person.id';
CREATE VIEW raw_place AS
  SELECT column_1 AS id, column_2 AS name, column_4 AS type, column_5 AS part_of
  FROM read_csv('{src}/static/place_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'id';
CREATE VIEW raw_organisation AS
  SELECT column_1 AS id, column_2 AS type, column_3 AS name, column_5 AS place_id
  FROM read_csv('{src}/static/organisation_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'id';
CREATE VIEW raw_tag AS
  SELECT column_1 AS id, column_2 AS name, column_4 AS class_id
  FROM read_csv('{src}/static/tag_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'id';
CREATE VIEW raw_tagclass AS
  SELECT column_1 AS id, column_2 AS name, column_4 AS parent_id
  FROM read_csv('{src}/static/tagclass_[0-9]*.csv', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'id';
