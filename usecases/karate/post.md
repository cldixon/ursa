---
title: "Thirty-four people and a split: Zachary's karate club in SQL"
description: "The smallest real social network, three questions, and the same answers as NetworkX."
usecase: karate
draft: true
tags: [community detection, centrality]
---

In the early 1970s the anthropologist Wayne Zachary spent two years watching a
university karate club. He wrote down which of its 34 members met outside the
club. During his study the instructor and the administrator fell out, and the
club split in two. Half a century later his 78 friendships are the first graph
most people meet. Here they are in Ursa, three questions, one SQL file each.

## The data

Members are nodes, 0 to 33, each with the side they joined after the split:
the instructor's ("Mr. Hi", member 0) or the administrator's ("Officer",
member 33). Friendships are edges, with no direction. The data ships with Ursa's
repository, so there is nothing to download.

```sql
CREATE PROPERTY GRAPH club
  VERTEX TABLES (members)
  EDGE TABLES (friendships SOURCE KEY (src) REFERENCES members (id)
                           DESTINATION KEY (dst) REFERENCES members (id));
```

## Who leads?

Counting friends gets you most of the way. PageRank also rewards friends who
are themselves well connected. Either way, the two rivals come out on top: the
administrator with 17 friends and a PageRank of 0.101, the instructor with 16
and 0.097. Member 32, on the administrator's side, is third.

## Could the graph have predicted the split?

Louvain looks only at the friendships. It never sees who went where. It finds
four groups. Three of them went entirely one way. The fourth has 11 of the
administrator's side and one of the instructor's. So 33 of 34 members sit in a
group whose majority made the same choice they did.

## Who holds it together?

Betweenness counts how many shortest paths between other members run through
someone. The instructor scores 231, well ahead of the administrator's 161. The
instructor is also the club's only articulation point: without them, the
friendships fall into three pieces, and six members are cut off from the rest.
Ursa answers that in one call, `articulation_points(club)`.

## Checked against NetworkX

Every answer above was checked against NetworkX 3.7. Degree and articulation
points match exactly, PageRank and betweenness to six digits, and the
modularity of the two Louvain partitions is within 0.002. At 34 nodes,
timings say nothing about speed, so this post leaves them out.

```report
file: reports/2026-12-13-cloud-4cpu-16gb-sample-0.16.0-dev-compare.md
columns: [Question, check]
caption: Ursa's answers checked against NetworkX's.
```
