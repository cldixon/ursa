-- The tables every size has, from the raw_* views that prep_v1.sql or
-- prep_spark.sql defined over LDBC's CSV files. Times are UTC, to the
-- millisecond. Every file is sorted by its key, so a rebuild is the same bytes
-- row for row.
COPY (SELECT CAST(p.id AS BIGINT) AS id, p.first_name, p.last_name, p.gender,
             CAST(p.birthday AS DATE) AS birthday,
             CAST(substr(p.created, 1, 23) AS TIMESTAMP(3)) AS created,
             p.ip, p.browser, l.languages, l.emails,
             CAST(p.city_id AS BIGINT) AS city_id
      FROM raw_person p LEFT JOIN raw_person_lists l ON l.id = p.id
      ORDER BY 1)
  TO '{out}/person.parquet' (FORMAT parquet, COMPRESSION zstd);

-- LDBC stores a friendship once and calls it undirected. Here it is two rows,
-- one each way, as LDBC's own SQL implementations load it.
COPY (SELECT * FROM (
        SELECT CAST(a AS BIGINT) AS src, CAST(b AS BIGINT) AS dst,
               CAST(substr(created, 1, 23) AS TIMESTAMP(3)) AS created FROM raw_knows
        UNION ALL
        SELECT CAST(b AS BIGINT), CAST(a AS BIGINT),
               CAST(substr(created, 1, 23) AS TIMESTAMP(3)) FROM raw_knows) k
      ORDER BY src, dst)
  TO '{out}/knows.parquet' (FORMAT parquet, COMPRESSION zstd);

-- LDBC's Message: posts and comments share one id space. reply_of is NULL for
-- a post, forum_id is NULL for a comment.
COPY (SELECT * FROM (
        SELECT CAST(id AS BIGINT) AS id, true AS is_post,
               CAST(substr(created, 1, 23) AS TIMESTAMP(3)) AS created,
               nullif(image_file, '') AS image_file, nullif(content, '') AS content,
               CAST(length AS INT) AS length, nullif(language, '') AS language,
               CAST(creator_id AS BIGINT) AS creator_id, CAST(country_id AS BIGINT) AS country_id,
               CAST(forum_id AS BIGINT) AS forum_id, CAST(NULL AS BIGINT) AS reply_of
        FROM raw_post
        UNION ALL
        SELECT CAST(id AS BIGINT), false, CAST(substr(created, 1, 23) AS TIMESTAMP(3)),
               CAST(NULL AS VARCHAR), nullif(content, ''),
               CAST(length AS INT), CAST(NULL AS VARCHAR),
               CAST(creator_id AS BIGINT), CAST(country_id AS BIGINT), CAST(NULL AS BIGINT),
               CAST(coalesce(nullif(reply_of_post, ''), nullif(reply_of_comment, '')) AS BIGINT)
        FROM raw_comment) m
      ORDER BY id)
  TO '{out}/message.parquet' (FORMAT parquet, COMPRESSION zstd);

COPY (SELECT CAST(id AS BIGINT) AS id, title,
             CAST(substr(created, 1, 23) AS TIMESTAMP(3)) AS created,
             CAST(nullif(moderator_id, '') AS BIGINT) AS moderator_id
      FROM raw_forum ORDER BY 1)
  TO '{out}/forum.parquet' (FORMAT parquet, COMPRESSION zstd);
COPY (SELECT CAST(forum_id AS BIGINT) AS forum_id, CAST(person_id AS BIGINT) AS person_id,
             CAST(substr(joined, 1, 23) AS TIMESTAMP(3)) AS joined
      FROM raw_member ORDER BY 1, 2)
  TO '{out}/has_member.parquet' (FORMAT parquet, COMPRESSION zstd);
COPY (SELECT CAST(person_id AS BIGINT) AS person_id, CAST(message_id AS BIGINT) AS message_id,
             CAST(substr(created, 1, 23) AS TIMESTAMP(3)) AS created
      FROM raw_likes ORDER BY 1, 2)
  TO '{out}/likes.parquet' (FORMAT parquet, COMPRESSION zstd);
COPY (SELECT CAST(message_id AS BIGINT) AS message_id, CAST(tag_id AS BIGINT) AS tag_id
      FROM raw_message_tag ORDER BY 1, 2)
  TO '{out}/has_tag.parquet' (FORMAT parquet, COMPRESSION zstd);
COPY (SELECT CAST(person_id AS BIGINT) AS person_id, CAST(tag_id AS BIGINT) AS tag_id
      FROM raw_interest ORDER BY 1, 2)
  TO '{out}/has_interest.parquet' (FORMAT parquet, COMPRESSION zstd);
COPY (SELECT CAST(person_id AS BIGINT) AS person_id, CAST(organisation_id AS BIGINT) AS organisation_id,
             CAST(class_year AS INT) AS class_year
      FROM raw_study ORDER BY 1, 2)
  TO '{out}/study_at.parquet' (FORMAT parquet, COMPRESSION zstd);
COPY (SELECT CAST(person_id AS BIGINT) AS person_id, CAST(organisation_id AS BIGINT) AS organisation_id,
             CAST(work_from AS INT) AS work_from
      FROM raw_work ORDER BY 1, 2)
  TO '{out}/work_at.parquet' (FORMAT parquet, COMPRESSION zstd);

-- v1 writes the type as 'country', Spark as 'Country': lower case here. The
-- DBpedia url columns are left out.
COPY (SELECT CAST(id AS BIGINT) AS id, name, lower(type) AS type,
             CAST(nullif(part_of, '') AS BIGINT) AS part_of
      FROM raw_place ORDER BY 1)
  TO '{out}/place.parquet' (FORMAT parquet, COMPRESSION zstd);
COPY (SELECT CAST(id AS BIGINT) AS id, name, lower(type) AS type,
             CAST(place_id AS BIGINT) AS place_id
      FROM raw_organisation ORDER BY 1)
  TO '{out}/organisation.parquet' (FORMAT parquet, COMPRESSION zstd);
COPY (SELECT CAST(id AS BIGINT) AS id, name, CAST(class_id AS BIGINT) AS class_id
      FROM raw_tag ORDER BY 1)
  TO '{out}/tag.parquet' (FORMAT parquet, COMPRESSION zstd);
COPY (SELECT CAST(id AS BIGINT) AS id, name, CAST(nullif(parent_id, '') AS BIGINT) AS parent_id
      FROM raw_tagclass ORDER BY 1)
  TO '{out}/tagclass.parquet' (FORMAT parquet, COMPRESSION zstd);
