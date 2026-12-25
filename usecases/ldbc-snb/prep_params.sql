-- One value for every query parameter, chosen from the data by a fixed rule, so
-- any size gets parameters that are neither empty nor extreme. prep.py replaces
-- the ic* values with the first line of LDBC's own parameter files
-- (substitution_parameters/interactive_N_param.txt) when the data came with
-- them. {out} holds the tables prep.sql wrote.
CREATE VIEW person AS FROM '{out}/person.parquet';
CREATE VIEW knows AS FROM '{out}/knows.parquet';
CREATE VIEW message AS FROM '{out}/message.parquet';
CREATE VIEW has_tag AS FROM '{out}/has_tag.parquet';
CREATE VIEW has_interest AS FROM '{out}/has_interest.parquet';
CREATE VIEW tag AS FROM '{out}/tag.parquet';
CREATE VIEW tagclass AS FROM '{out}/tagclass.parquet';
CREATE VIEW place AS FROM '{out}/place.parquet';
CREATE VIEW organisation AS FROM '{out}/organisation.parquet';
CREATE VIEW work_at AS FROM '{out}/work_at.parquet';
CREATE VIEW study_at AS FROM '{out}/study_at.parquet';

-- The start person: a median number of friends; of those, the most messages.
CREATE VIEW degrees AS SELECT src AS id, count(*) AS friends FROM knows GROUP BY src;
CREATE VIEW sent AS SELECT creator_id AS id, count(*) AS messages FROM message GROUP BY creator_id;
CREATE VIEW start_person AS
  SELECT d.id FROM degrees d JOIN sent s ON s.id = d.id
  ORDER BY abs(d.friends - (SELECT median(friends) FROM degrees)), s.messages DESC, d.id LIMIT 1;

-- Friends, and friends of friends, of the start person.
CREATE VIEW friends AS SELECT dst AS id FROM knows WHERE src IN (SELECT id FROM start_person);
CREATE VIEW circle AS
  SELECT id FROM friends
  UNION
  SELECT dst FROM knows WHERE src IN (SELECT id FROM friends) AND dst NOT IN (SELECT id FROM start_person);
-- Three steps away exactly.
CREATE VIEW third AS
  SELECT DISTINCT dst AS id FROM knows
  WHERE src IN (SELECT id FROM circle) AND dst NOT IN (SELECT id FROM circle)
    AND dst NOT IN (SELECT id FROM start_person);
CREATE VIEW far_person AS
  SELECT t.id FROM third t LEFT JOIN sent s ON s.id = t.id
  ORDER BY coalesce(s.messages, 0) DESC, t.id LIMIT 1;

-- IC14: of those, the one with the most ways in from the circle.
CREATE VIEW well_known AS
  SELECT k.dst AS id FROM knows k JOIN circle c ON c.id = k.src JOIN third t ON t.id = k.dst
  GROUP BY k.dst ORDER BY count(*) DESC, k.dst LIMIT 1;

CREATE VIEW home AS
  SELECT p.id, ci.part_of AS country_id FROM person p JOIN place ci ON ci.id = p.city_id;
CREATE VIEW countries AS
  SELECT co.id, co.name, count(*) AS people,
         row_number() OVER (ORDER BY count(*) DESC, co.name) AS rank
  FROM home h JOIN place co ON co.id = h.country_id GROUP BY co.id, co.name;
CREATE VIEW cities AS
  SELECT ci.id, h.country_id, count(*) AS people,
         row_number() OVER (PARTITION BY h.country_id ORDER BY count(*) DESC, ci.id) AS rank
  FROM person p JOIN place ci ON ci.id = p.city_id JOIN home h ON h.id = p.id
  GROUP BY ci.id, h.country_id;

-- IC3: the two countries most people of the circle wrote from, both abroad.
CREATE VIEW abroad AS
  SELECT DISTINCT m.creator_id AS id, m.country_id FROM message m
  JOIN home h ON h.id = m.creator_id
  WHERE m.country_id <> h.country_id AND m.creator_id IN (SELECT id FROM circle);
CREATE VIEW travel AS
  SELECT x.name AS x, y.name AS y FROM abroad a JOIN abroad b ON b.id = a.id AND a.country_id < b.country_id
  JOIN place x ON x.id = a.country_id JOIN place y ON y.id = b.country_id
  GROUP BY x.name, y.name ORDER BY count(*) DESC, x.name, y.name LIMIT 1;

CREATE VIEW busy_tags AS
  SELECT t.id, t.name, t.class_id, count(*) AS messages FROM has_tag h JOIN tag t ON t.id = h.tag_id
  GROUP BY t.id, t.name, t.class_id;
CREATE VIEW busy_tag AS SELECT * FROM busy_tags ORDER BY messages DESC, name LIMIT 1;
CREATE VIEW busy_class AS
  SELECT c.name, sum(b.messages) AS messages FROM busy_tags b JOIN tagclass c ON c.id = b.class_id
  GROUP BY c.name ORDER BY messages DESC, c.name LIMIT 1;
CREATE VIEW liked_tag AS
  SELECT t.name FROM has_interest i JOIN tag t ON t.id = i.tag_id
  GROUP BY t.name ORDER BY count(*) DESC, t.name LIMIT 1;
CREATE VIEW circle_name AS
  SELECT p.first_name AS name FROM person p JOIN circle c ON c.id = p.id
  GROUP BY p.first_name ORDER BY count(*) DESC, p.first_name LIMIT 1;
CREATE VIEW circle_tag AS
  SELECT t.name FROM message m JOIN circle c ON c.id = m.creator_id JOIN has_tag h ON h.message_id = m.id
  JOIN tag t ON t.id = h.tag_id WHERE m.is_post
  GROUP BY t.name ORDER BY count(*) DESC, t.name LIMIT 1;
CREATE VIEW circle_work AS
  SELECT co.name, max(w.work_from) + 1 AS before FROM work_at w JOIN circle c ON c.id = w.person_id
  JOIN organisation o ON o.id = w.organisation_id JOIN place co ON co.id = o.place_id
  GROUP BY co.name ORDER BY count(*) DESC, co.name LIMIT 1;

-- The last quarter of the messages, by count, starts here.
CREATE VIEW recent AS
  SELECT date_trunc('day', created) AS day FROM (
    SELECT created, row_number() OVER (ORDER BY created, id) AS n, count(*) OVER () AS total FROM message)
  WHERE n = CAST(ceil(total * 0.75) AS BIGINT);
CREATE VIEW span AS
  SELECT date_trunc('day', min(created)) AS first_day,
         date_trunc('day', max(created)) + INTERVAL '1 day' AS last_day FROM message;

-- BI20: the person and the company two "studied together" friendships apart.
CREATE VIEW classmates AS
  SELECT DISTINCT k.src, k.dst FROM knows k JOIN study_at a ON a.person_id = k.src
  JOIN study_at b ON b.person_id = k.dst AND b.organisation_id = a.organisation_id;
CREATE VIEW recruit AS
  SELECT a.src AS person, o.name AS company
  FROM classmates a JOIN classmates b ON b.src = a.dst AND b.dst <> a.src
  JOIN work_at w ON w.person_id = b.dst JOIN organisation o ON o.id = w.organisation_id
  WHERE NOT EXISTS (SELECT 1 FROM work_at x WHERE x.person_id = a.src AND x.organisation_id = o.id)
  ORDER BY a.src, o.name LIMIT 1;

CREATE VIEW rule AS SELECT
  s.id AS ic1_person, cn.name AS ic1_first_name,
  s.id AS ic2_person, sp.last_day AS ic2_max_date,
  s.id AS ic3_person, sp.first_day AS ic3_start, sp.last_day AS ic3_end, t.x AS ic3_country_x, t.y AS ic3_country_y,
  s.id AS ic4_person, r.day AS ic4_start, r.day + INTERVAL '30 days' AS ic4_end,
  s.id AS ic5_person, r.day AS ic5_min_date,
  s.id AS ic6_person, ct.name AS ic6_tag,
  s.id AS ic7_person, s.id AS ic8_person,
  s.id AS ic9_person, sp.last_day AS ic9_max_date,
  s.id AS ic10_person, CAST(5 AS INT) AS ic10_month,
  s.id AS ic11_person, cw.name AS ic11_country, CAST(cw.before AS INT) AS ic11_before_year,
  s.id AS ic12_person, bc.name AS ic12_tag_class,
  s.id AS ic13_person1, f.id AS ic13_person2,
  s.id AS ic14_person1, w.id AS ic14_person2,
  bc.name AS bi3_tag_class, c1.name AS bi3_country,
  bt.name AS bi5_tag, bt.name AS bi7_tag,
  r.day AS bi9_start, sp.last_day AS bi9_end,
  s.id AS bi10_person, c1.name AS bi10_country, bc.name AS bi10_tag_class,
  c1.name AS bi11_country, sp.first_day AS bi11_start, sp.last_day AS bi11_end,
  c1.name AS bi14_country1, c2.name AS bi14_country2,
  s.id AS bi15_person1, f.id AS bi15_person2, sp.first_day AS bi15_start, r.day AS bi15_end,
  bt.name AS bi17_tag, CAST(4 AS INT) AS bi17_hours,
  lt.name AS bi18_tag,
  ci1.id AS bi19_city1, ci2.id AS bi19_city2,
  rc.person AS bi20_person, rc.company AS bi20_company
FROM start_person s CROSS JOIN far_person f CROSS JOIN well_known w CROSS JOIN span sp CROSS JOIN recent r
CROSS JOIN travel t CROSS JOIN busy_tag bt CROSS JOIN busy_class bc CROSS JOIN liked_tag lt
CROSS JOIN circle_name cn CROSS JOIN circle_tag ct CROSS JOIN circle_work cw
CROSS JOIN (SELECT * FROM countries WHERE rank = 1) c1
CROSS JOIN (SELECT * FROM countries WHERE rank = 2) c2
CROSS JOIN (SELECT * FROM cities WHERE rank = 1) ci1
CROSS JOIN (SELECT * FROM cities WHERE rank = 1) ci2
CROSS JOIN recruit rc
WHERE ci1.country_id = c1.id AND ci2.country_id = c2.id;
