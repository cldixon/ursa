"""Download every source in usecase.toml once into ``--cache``, check its
SHA-256, and write ``<cache>/raw/provenance.json``. Never into the repository.

Copy ``usecases/airlines/fetch.py``: it reads the sources from usecase.toml and
needs no change unless a source needs more than one HTTP GET.
"""
