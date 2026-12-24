# Provenance

**Generated, not crawled.** Every domain here is made up. No name, link, rank
or count in this directory says anything about the real web.

- Made by `prep.py --size sample`, which runs `fixture.py` (seed 119) and
  then the same conversion the real release goes through. The names end in
  `.example`, `.test` and `.invalid`, which RFC 2606 reserves, so none of them
  can be a site.
- The layout is Common Crawl's, read from its own tools:
  https://github.com/commoncrawl/cc-webgraph at commit
  `df9cccfcfa25b966a0de712162018e4897ee3727` (Apache 2.0). Vertices are
  `id <tab> reversed name <tab> number of hosts`, edges `from_id <tab> to_id`,
  ranks `#harmonicc_pos #harmonicc_val #pr_pos #pr_val #host_rev #n_hosts`,
  each gzipped.
- The ranks were computed by NetworkX (`harmonic_centrality`, `pagerank` with
  damping 0.85), not by Ursa, and written as Common Crawl writes them:
  harmonic centrality as a 32-bit float, equal scores in id order. That is
  what makes the rank check in the queries a check. The real harmonic ranks
  are an estimate (HyperBall); these are exact.
- 3,227 domains, 30,382 links; the cut has 1,000 domains and
  7,576 links.
- Planted: twelve topics of 100 to 420 domains (the name says which), whose
  links stay in the topic four times in five; six `platform` domains every
  topic links to; a link farm of 120 `invalid.farm-NNN` domains and their
  `invalid.farm-target`, linked by nobody else; 25 `island` pairs.
- Licence: the same as this repository. No third-party data is in it.
