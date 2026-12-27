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
  SELECT column00 AS created, column01 AS id, column02 AS first_name, column03 AS last_name,
         column04 AS gender, column05 AS birthday, column06 AS ip, column07 AS browser,
         column08 AS city_id, column09 AS languages, column10 AS emails
  FROM read_csv('{src}/dynamic/Person/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column00 <> 'creationDate';
CREATE VIEW raw_person AS
  SELECT id, first_name, last_name, gender, birthday, created, ip, browser, city_id FROM raw_person_all;
CREATE VIEW raw_person_lists AS SELECT id, languages, emails FROM raw_person_all;
CREATE VIEW raw_knows AS
  SELECT column1 AS a, column2 AS b, column0 AS created
  FROM read_csv('{src}/dynamic/Person_knows_Person/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'creationDate';
CREATE VIEW raw_post AS
  SELECT column01 AS id, column02 AS image_file, column00 AS created, column03 AS ip,
         column04 AS browser, column05 AS language, column06 AS content, column07 AS length,
         column08 AS creator_id, column09 AS forum_id, column10 AS country_id
  FROM read_csv('{src}/dynamic/Post/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column00 <> 'creationDate';
CREATE VIEW raw_comment AS
  SELECT column1 AS id, column0 AS created, column2 AS ip, column3 AS browser,
         column4 AS content, column5 AS length, column6 AS creator_id, column7 AS country_id,
         column8 AS reply_of_post, column9 AS reply_of_comment
  FROM read_csv('{src}/dynamic/Comment/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'creationDate';
CREATE VIEW raw_forum AS
  SELECT column1 AS id, column2 AS title, column0 AS created, column3 AS moderator_id
  FROM read_csv('{src}/dynamic/Forum/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'creationDate';
CREATE VIEW raw_member AS
  SELECT column1 AS forum_id, column2 AS person_id, column0 AS joined
  FROM read_csv('{src}/dynamic/Forum_hasMember_Person/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'creationDate';
CREATE VIEW raw_likes AS
  SELECT column1 AS person_id, column2 AS message_id, column0 AS created
  FROM read_csv(['{src}/dynamic/Person_likes_Post/part-*{ext}', '{src}/dynamic/Person_likes_Comment/part-*{ext}'],
                header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'creationDate';
CREATE VIEW raw_message_tag AS
  SELECT column1 AS message_id, column2 AS tag_id
  FROM read_csv(['{src}/dynamic/Post_hasTag_Tag/part-*{ext}', '{src}/dynamic/Comment_hasTag_Tag/part-*{ext}'],
                header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'creationDate';
CREATE VIEW raw_interest AS
  SELECT column1 AS person_id, column2 AS tag_id
  FROM read_csv('{src}/dynamic/Person_hasInterest_Tag/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'creationDate';
CREATE VIEW raw_study AS
  SELECT column1 AS person_id, column2 AS organisation_id, column3 AS class_year
  FROM read_csv('{src}/dynamic/Person_studyAt_University/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'creationDate';
CREATE VIEW raw_work AS
  SELECT column1 AS person_id, column2 AS organisation_id, column3 AS work_from
  FROM read_csv('{src}/dynamic/Person_workAt_Company/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'creationDate';
CREATE VIEW raw_place AS
  SELECT column0 AS id, column1 AS name, column3 AS type, column4 AS part_of
  FROM read_csv('{src}/static/Place/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'id';
CREATE VIEW raw_organisation AS
  SELECT column0 AS id, column1 AS type, column2 AS name, column4 AS place_id
  FROM read_csv('{src}/static/Organisation/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'id';
CREATE VIEW raw_tag AS
  SELECT column0 AS id, column1 AS name, column3 AS class_id
  FROM read_csv('{src}/static/Tag/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'id';
CREATE VIEW raw_tagclass AS
  SELECT column0 AS id, column1 AS name, column3 AS parent_id
  FROM read_csv('{src}/static/TagClass/part-*{ext}', header => false, delim => '|', quote => '{q}')
  WHERE column0 <> 'id';
