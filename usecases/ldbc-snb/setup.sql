-- The LDBC Social Network Benchmark schema as one property graph: seven node
-- tables and seventeen edge labels. {data} is the size's data directory.
CREATE VIEW person AS FROM '{data}/person.parquet';
CREATE VIEW message AS FROM '{data}/message.parquet';
CREATE VIEW forum AS FROM '{data}/forum.parquet';
CREATE VIEW tag AS FROM '{data}/tag.parquet';
CREATE VIEW tagclass AS FROM '{data}/tagclass.parquet';
CREATE VIEW place AS FROM '{data}/place.parquet';
CREATE VIEW organisation AS FROM '{data}/organisation.parquet';

-- Many-to-many relationships have a table of their own. knows holds each
-- friendship twice, once each way.
CREATE VIEW knows AS FROM '{data}/knows.parquet';
CREATE VIEW likes AS FROM '{data}/likes.parquet';
CREATE VIEW has_member AS FROM '{data}/has_member.parquet';
CREATE VIEW has_tag AS FROM '{data}/has_tag.parquet';
CREATE VIEW has_interest AS FROM '{data}/has_interest.parquet';
CREATE VIEW study_at AS FROM '{data}/study_at.parquet';
CREATE VIEW work_at AS FROM '{data}/work_at.parquet';

-- One row: each query's parameters, chosen by prep.py.
CREATE VIEW params AS FROM '{data}/params.parquet';

-- Many-to-one relationships are a column of the node table, so the node table
-- is its own edge table: message (id) -> person (creator_id) is has_creator.
CREATE PROPERTY GRAPH snb
  VERTEX TABLES (
    person KEY (id), message KEY (id), forum KEY (id), tag KEY (id),
    tagclass KEY (id), place KEY (id), organisation KEY (id))
  EDGE TABLES (
    knows SOURCE KEY (src) REFERENCES person (id)
          DESTINATION KEY (dst) REFERENCES person (id),
    likes SOURCE KEY (person_id) REFERENCES person (id)
          DESTINATION KEY (message_id) REFERENCES message (id),
    has_member SOURCE KEY (forum_id) REFERENCES forum (id)
               DESTINATION KEY (person_id) REFERENCES person (id),
    has_tag SOURCE KEY (message_id) REFERENCES message (id)
            DESTINATION KEY (tag_id) REFERENCES tag (id),
    has_interest SOURCE KEY (person_id) REFERENCES person (id)
                 DESTINATION KEY (tag_id) REFERENCES tag (id),
    study_at SOURCE KEY (person_id) REFERENCES person (id)
             DESTINATION KEY (organisation_id) REFERENCES organisation (id),
    work_at SOURCE KEY (person_id) REFERENCES person (id)
            DESTINATION KEY (organisation_id) REFERENCES organisation (id),
    message AS has_creator SOURCE KEY (id) REFERENCES message (id)
            DESTINATION KEY (creator_id) REFERENCES person (id),
    message AS posted_in SOURCE KEY (id) REFERENCES message (id)
            DESTINATION KEY (forum_id) REFERENCES forum (id),
    message AS reply_of SOURCE KEY (id) REFERENCES message (id)
            DESTINATION KEY (reply_of) REFERENCES message (id),
    message AS sent_from SOURCE KEY (id) REFERENCES message (id)
            DESTINATION KEY (country_id) REFERENCES place (id),
    forum AS has_moderator SOURCE KEY (id) REFERENCES forum (id)
          DESTINATION KEY (moderator_id) REFERENCES person (id),
    person AS lives_in SOURCE KEY (id) REFERENCES person (id)
           DESTINATION KEY (city_id) REFERENCES place (id),
    organisation AS based_in SOURCE KEY (id) REFERENCES organisation (id)
                 DESTINATION KEY (place_id) REFERENCES place (id),
    place AS part_of SOURCE KEY (id) REFERENCES place (id)
          DESTINATION KEY (part_of) REFERENCES place (id),
    tag AS has_type SOURCE KEY (id) REFERENCES tag (id)
        DESTINATION KEY (class_id) REFERENCES tagclass (id),
    tagclass AS subclass_of SOURCE KEY (id) REFERENCES tagclass (id)
             DESTINATION KEY (parent_id) REFERENCES tagclass (id));

-- LDBC weights a friendship by how much the two people reply to each other
-- (IC14 v2, BI19), and leaves out friends who never do. Fewer steps and more
-- replies make a cheaper path.
CREATE VIEW trusted AS
  SELECT k.src, k.dst, CAST(greatest(round(40 - sqrt(t.replies)), 1) AS BIGINT) AS weight
  FROM knows k JOIN (
    SELECT least(c.creator_id, m.creator_id) AS lo, greatest(c.creator_id, m.creator_id) AS hi, count(*) AS replies
    FROM message c JOIN message m ON m.id = c.reply_of
    WHERE c.creator_id <> m.creator_id GROUP BY 1, 2) t
    ON t.lo = least(k.src, k.dst) AND t.hi = greatest(k.src, k.dst);
CREATE PROPERTY GRAPH trust
  VERTEX TABLES (person KEY (id))
  EDGE TABLES (trusted SOURCE KEY (src) REFERENCES person (id)
                       DESTINATION KEY (dst) REFERENCES person (id));

-- BI20: friends who went to the same university, weighted by the years between them.
CREATE VIEW studied_with AS
  SELECT k.src, k.dst, CAST(min(abs(a.class_year - b.class_year)) + 1 AS BIGINT) AS weight
  FROM knows k JOIN study_at a ON a.person_id = k.src
  JOIN study_at b ON b.person_id = k.dst AND b.organisation_id = a.organisation_id
  GROUP BY k.src, k.dst;
CREATE PROPERTY GRAPH classmates
  VERTEX TABLES (person KEY (id))
  EDGE TABLES (studied_with SOURCE KEY (src) REFERENCES person (id)
                            DESTINATION KEY (dst) REFERENCES person (id));

-- BI15: every friendship, weighted by the replies between the two people in
-- forums opened in the query's time window.
-- threads, the post at the root of every message, is a recursive query: at
-- scale factor 1 it was faster than the ANY SHORTEST form (reports/). A view
-- over a GRAPH_TABLE would work too, since URSA-213 was fixed.
CREATE VIEW threads AS
  WITH RECURSIVE t AS (
    SELECT id, id AS root_id, forum_id FROM message WHERE is_post
    UNION ALL
    SELECT m.id, t.root_id, t.forum_id FROM message m JOIN t ON m.reply_of = t.id)
  SELECT * FROM t;
CREATE VIEW forum_ties AS
  SELECT k.src, k.dst, 1.0 / (1.0 + coalesce(t.score, 0)) AS weight
  FROM knows k LEFT JOIN (
    SELECT least(c.creator_id, m.creator_id) AS lo, greatest(c.creator_id, m.creator_id) AS hi,
           sum(CASE WHEN m.is_post THEN 1.0 ELSE 0.5 END) AS score
    FROM message c JOIN message m ON m.id = c.reply_of JOIN threads th ON th.id = c.id
    JOIN forum f ON f.id = th.forum_id CROSS JOIN params
    WHERE f.created BETWEEN bi15_start AND bi15_end
    GROUP BY 1, 2) t ON t.lo = least(k.src, k.dst) AND t.hi = greatest(k.src, k.dst);
CREATE PROPERTY GRAPH forum_trust
  VERTEX TABLES (person KEY (id))
  EDGE TABLES (forum_ties SOURCE KEY (src) REFERENCES person (id)
                          DESTINATION KEY (dst) REFERENCES person (id));
