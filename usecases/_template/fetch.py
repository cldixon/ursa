"""Download every source in usecase.toml once into ``--cache``, check its
SHA-256, and write ``<cache>/raw/provenance.json``. Never into the repository.

For plain downloads, copy the airlines use case's ``fetch.py``: it reads the
sources from usecase.toml and needs no change unless a source needs more than
one HTTP GET. ``usecases/karate/fetch.py`` only checks files already in the
repository.
"""
