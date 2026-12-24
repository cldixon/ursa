-- LDBC SNB datagen for Spark output (BI and Interactive v2), CSV in the
-- "composite-merged-fk" layout: {src} is the directory that holds static/ and
-- dynamic/ (graphs/csv/bi/composite-merged-fk/initial_snapshot), with one
-- directory per entity (dynamic/Person/part-*.csv or .csv.gz). Columns are
-- read by position, in the order of LDBC's own load schema
-- (ldbc_snb_bi, umbra/ddl/schema-composite-merged-fk.sql).
--
-- {ext} is .csv or .csv.gz, whichever the download has. The WHERE drops the
-- header row of every part file. In this layout a person's languages and
-- e-mail addresses are already lists joined with ';'.
CREATE VIEW raw_person_all AS
  SELECT column_1 AS created, column_2 AS id, column_3 AS first_name, column_4 AS last_name,
         column_5 AS gender, column_6 AS birthday, column_7 AS ip, column_8 AS browser,
         column_9 AS city_id, column_10 AS languages, column_11 AS emails
  FROM read_csv('{src}/dynamic/Person/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'creationDate';
CREATE VIEW raw_person AS
  SELECT id, first_name, last_name, gender, birthday, created, ip, browser, city_id FROM raw_person_all;
CREATE VIEW raw_person_lists AS SELECT id, languages, emails FROM raw_person_all;
CREATE VIEW raw_knows AS
  SELECT column_2 AS a, column_3 AS b, column_1 AS created
  FROM read_csv('{src}/dynamic/Person_knows_Person/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'creationDate';
CREATE VIEW raw_post AS
  SELECT column_2 AS id, column_3 AS image_file, column_1 AS created, column_4 AS ip,
         column_5 AS browser, column_6 AS language, column_7 AS content, column_8 AS length,
         column_9 AS creator_id, column_10 AS forum_id, column_11 AS country_id
  FROM read_csv('{src}/dynamic/Post/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'creationDate';
CREATE VIEW raw_comment AS
  SELECT column_2 AS id, column_1 AS created, column_3 AS ip, column_4 AS browser,
         column_5 AS content, column_6 AS length, column_7 AS creator_id, column_8 AS country_id,
         column_9 AS reply_of_post, column_10 AS reply_of_comment
  FROM read_csv('{src}/dynamic/Comment/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'creationDate';
CREATE VIEW raw_forum AS
  SELECT column_2 AS id, column_3 AS title, column_1 AS created, column_4 AS moderator_id
  FROM read_csv('{src}/dynamic/Forum/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'creationDate';
CREATE VIEW raw_member AS
  SELECT column_2 AS forum_id, column_3 AS person_id, column_1 AS joined
  FROM read_csv('{src}/dynamic/Forum_hasMember_Person/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'creationDate';
CREATE VIEW raw_likes AS
  SELECT column_2 AS person_id, column_3 AS message_id, column_1 AS created
  FROM read_csv(['{src}/dynamic/Person_likes_Post/part-*{ext}', '{src}/dynamic/Person_likes_Comment/part-*{ext}'],
                header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'creationDate';
CREATE VIEW raw_message_tag AS
  SELECT column_2 AS message_id, column_3 AS tag_id
  FROM read_csv(['{src}/dynamic/Post_hasTag_Tag/part-*{ext}', '{src}/dynamic/Comment_hasTag_Tag/part-*{ext}'],
                header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'creationDate';
CREATE VIEW raw_interest AS
  SELECT column_2 AS person_id, column_3 AS tag_id
  FROM read_csv('{src}/dynamic/Person_hasInterest_Tag/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'creationDate';
CREATE VIEW raw_study AS
  SELECT column_2 AS person_id, column_3 AS organisation_id, column_4 AS class_year
  FROM read_csv('{src}/dynamic/Person_studyAt_University/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'creationDate';
CREATE VIEW raw_work AS
  SELECT column_2 AS person_id, column_3 AS organisation_id, column_4 AS work_from
  FROM read_csv('{src}/dynamic/Person_workAt_Company/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'creationDate';
CREATE VIEW raw_place AS
  SELECT column_1 AS id, column_2 AS name, column_4 AS type, column_5 AS part_of
  FROM read_csv('{src}/static/Place/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'id';
CREATE VIEW raw_organisation AS
  SELECT column_1 AS id, column_2 AS type, column_3 AS name, column_5 AS place_id
  FROM read_csv('{src}/static/Organisation/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'id';
CREATE VIEW raw_tag AS
  SELECT column_1 AS id, column_2 AS name, column_4 AS class_id
  FROM read_csv('{src}/static/Tag/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'id';
CREATE VIEW raw_tagclass AS
  SELECT column_1 AS id, column_2 AS name, column_4 AS parent_id
  FROM read_csv('{src}/static/TagClass/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column_1 <> 'id';
