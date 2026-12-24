# Provenance

**Everything in this directory is made up.** There is no source: `fixture.py`
wrote it, from chains typed in by hand and filler drawn with a fixed seed. No
number computed from it says anything about real airworthiness directives,
aircraft, manufacturers or operators.

It is invented in ways that can't be mistaken for the real thing:

- AD numbers use biweekly periods 41 to 66. Real ones stop at 26 or 27.
- N-numbers start with `N0`. The FAA never issues a leading zero.
- The makes (Norwick, Tarnfield, Quillon, Velmora, Brackwater, Dunmarrow),
  models and companies (Imaginary Air Lines and so on) are fictional.
- No person is named. Aircraft owned by a person have no owner name, as in
  the pipeline URSA-110 describes.

| File | What it is |
|---|---|
| `raw/ad-final-rules.parquet` | 255 rows in the columns assumed of plane-text's `ad-final-rules`, one of them a correction of another |
| `raw/aircraft.parquet` | 278 rows in the columns assumed of plane-text's `aircraft` |
| `truth.json` | The answers planted by `fixture.py`: true chains, true models of every AD and aircraft, true companies |
| the other `.parquet` files | What `prep.py --size sample` makes of `raw/`: 256 ADs (2 only mentioned by others), 129 supersedes edges, 23 models, 447 applies_to edges, 278 aircraft, 7 operators |

Rebuild: `python3 usecases/ad-chains/fixture.py`, then
`python3 usecases/ad-chains/prep.py --size sample`. Both are deterministic.

Licence: written for this repository, under the repository's own licence.
