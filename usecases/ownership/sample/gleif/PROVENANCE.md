# Provenance

**This part of the sample is real**: a few whole groups cut from the
GLEIF golden copy published on 2026-12-24 at 08:00 UTC. The rows are GLEIF's,
less the names of entities that hold no other. `usecase.toml` has the URLs and
the SHA-256 of the three files.

Licence: CC0 1.0. GLEIF's own terms page (www.gleif.org) could not be opened
where this was made, so the licence is from a web search's extract of it.

The groups were picked because each shows something, so counts from this cut say
nothing about GLEIF as a whole. Each is every entity linked to the one named, by
direct parent, ultimate parent or branch records:

- `U4LOSYZ7YG4W3S5F2G91`: Standard Chartered: a chain nine levels deep
- `549300XMP3KDCKJXIU47`: Marsh McLennan
- `5493001K8NJSB0VWJ635`: Starwood Real Estate Income Trust: a missing step below the top
- `ZXTILKJKG63JELOEG630`: Amazon: the same
- `549300UINV5RINHGMG07`: Skanska: two tops with no link
- `549300N7NOBBURL1XC48`: VMware, Broadcom and Dell
- `213800HRMKKTYH7SKA24`: Liberty Global and Sunrise
- `549300VSXHFQVR770L55`: Univar Solutions
- `5299001JPPT2QFTV5D76`: ams-OSRAM: records that stop part-way up
- `5493007CT6ATBZ2L6826`: JBT Marel
- `969500DCGMF1DNOXFH76`: Bel and Unibel
- `CMTK1YBYNLPLIS3QLI53`: Andeavor and Western Refining
- `549300LFMTIIB6GGZG53`: JYP Orlando: two entities that each name the other as parent
- `5493003WY5Z3H8SNIN46`: International Sales and Impact: the same

- Built by `prep.py --size gleif-sample`.
- 840 nodes: 840 companies, 0 people; 0 flagged as sanctioned.
- 1,491 edges:
  - gleif `branch`: 11
  - gleif `direct`: 679
  - gleif `ultimate`: 801
- Left out, or worth knowing:
