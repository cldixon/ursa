# Provenance

**This data is generated. It is not IBM's data, not Elliptic's, and not real
transfers.** The banks, accounts and amounts are random, and nothing measured
on it says how common laundering is or how well a rule works at a bank.

- Made by `generate.py --seed 120` in this directory, and turned into Parquet by
  `prep.py --size sample`. Python's standard library only; the same seed gives
  the same files.
- The generated CSV has the columns of `HI-Small_Trans.csv` in IBM's
  "Transactions for Anti Money Laundering" data set, so the reader is the one
  `--size mid` uses. The column names were checked against IBM's own reader,
  `format_kaggle_files.py` in https://github.com/IBM/Multi-GNN at commit
  `252b0252afca109d1d216c411c59ff70753b25fc`. No row was copied.
- Licence: the repository's own (MIT or Apache 2.0). No outside data is in it.

- Accounts: 1,996
- Transfers: 10,672
- Transfers from an account to itself (kept; setup.sql leaves them out): 106
- Laundering transfers: 341
- Labelled attempts: 51
- Decoys: 63
- Rows of the pattern file not found: 0

Files: `nodes.parquet` (accounts), `edges.parquet` (transfers) and
`truth.parquet` (which transfers belong to which planted attempt or decoy).
Columns are described at the top of `prep.py`, the planted shapes at the top of
`generate.py`.
