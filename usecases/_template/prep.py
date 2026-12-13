"""Build ``nodes.parquet`` and ``edges.parquet`` for a size from the cache:
``--size sample`` writes the committed ``sample/`` (under 5 MB, with a
``PROVENANCE.md`` giving the counts of what was left out and the licence),
``--size mid`` and ``--size full`` write ``<cache>/<size>/``. Every size has
the same columns, so the same queries run on each.

See ``usecases/karate/prep.py`` for a worked one: the ``ursa`` binary writes
the Parquet files in SQL.
"""
