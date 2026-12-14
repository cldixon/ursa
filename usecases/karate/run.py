"""Run this use case: ``python3 usecases/<slug>/run.py --size sample``.

Every step is its own ``ursa`` process, measured and checked by the shared
runner (``usecases/_runner/``); ``--help`` lists the options.
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "_runner"))

from usecase import main  # noqa: E402

if __name__ == "__main__":
    sys.exit(main(HERE))
