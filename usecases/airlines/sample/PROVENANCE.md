# Provenance of this sample

Built by `prep.py --size sample` (the SQL in `prep_sample.sql`) from the OpenFlights files pinned in `usecase.toml` (commit 2e38b7b of `jpatokal/openflights`).

- Routes read: 67,663
- Left out, with stops: 11
- Left out, unknown airport: 571
- Left out, self-loop: 1
- Route rows kept: 67,080, of which codeshares (another airline operates the flight): 14,508 (22%)
- Airport pairs (directed, nonstop): 37,123
- Of which only codeshare rows (`operators` = 0): 3,054
- Airports with at least one route: 3,265

## Licence

This is a derived database of the OpenFlights Airport, Airline and Route databases, which are made available under the Open Database License (ODbL) 1.0: https://opendatacommons.org/licenses/odbl/1-0/. Their contents are under the Database Contents License (DbCL) 1.0. This derived database is made available under the ODbL 1.0 too. Source: https://openflights.org/data, https://github.com/jpatokal/openflights/tree/master/data.
