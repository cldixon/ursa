---
# The post is a page of the site's blog, https://ursagraph.dev/blog/<slug>/
# (site/README.md, The blog). A second post, post-<name>.md, is
# /blog/<slug>-<name>/.
title: ""
# One or two sentences: under the title in the blog's index, in the feed and in
# search results.
description: ""
# The use case's directory name.
usecase: example
# true keeps it off the site: only pull request previews and `bun run dev` show
# it. Setting it to false publishes the post, which is CL's decision.
draft: true
# The day it is published. Needed when draft is false; leave it out until then.
# date: 2026-12-31
# Optional: a few subjects, in lower case.
tags: []
---

<!-- Comments like this one are left out of the page. About 800 to 1,500 words. Plain words, short sentences, no hype. A number
goes in only if a committed report (reports/) has it.

1. The question, in the reader's terms.
2. The data: where it comes from, its licence, its shape.
3. Three to five queries, each with its result and one line on what it shows.
4. The comparison: a small table, and an honest line on where Ursa is slower.
5. Anything about rerunning it that is not in usecase.toml. The site ends every
   post with a "Run it yourself" block made from usecase.toml: the story, the
   Shell link for the sample, the commands for the full data, and the sources
   with their licences.

A comparison's table comes from its report, not typed by hand. Put a block like
this where the table goes; the site draws the table, and the build fails if the
report, the table or a column is not there:

```report
file: reports/<date>-<machine>-<size>-<release>-compare.md
columns: [Question, ursa, networkx, check]
chart: [ursa, networkx]
caption: Seconds, whole process. 4 CPUs.
```

- file: a report in this use case's reports/. The caption always ends with it.
- columns: which columns, in order, as the report spells them. All of them if
  left out. The first one names the rows.
  Quote a name with a comma in it: "networkx, whole process".
- chart: optional, columns of numbers to draw as bars too, all on one scale.
- caption: optional, what the numbers are.
- table: optional, 1 for the report's first table, 2 for its second. Needed when
  more than one has the columns.

Images sit beside the post: ![what it shows](picture.svg). A relative link to
another post goes to its page, and one to any other file to that file on GitHub. -->
