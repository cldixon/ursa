#!/bin/sh
# Build the GAP Benchmark Suite at the commit in ../pins.toml, and the cells
# that time its kernels. Needs git, make, a C++ compiler with OpenMP, and
# Python 3.11 or later.
#
#   build.sh [DIR]      default: $GAPBS_DIR, else ~/.cache/ursa-usecases/_engines/gapbs
set -eu
here=$(cd "$(dirname "$0")" && pwd)
pin() { "${PYTHON:-python3}" "$here/../pins.py" "$1"; }
dir=${1:-${GAPBS_DIR:-$HOME/.cache/ursa-usecases/_engines/gapbs}}
commit=$(pin gap.commit)

[ -d "$dir/.git" ] || git clone --quiet "$(pin gap.url)" "$dir"
git -C "$dir" cat-file -e "$commit^{commit}" 2>/dev/null || git -C "$dir" fetch --quiet origin
git -C "$dir" checkout --quiet "$commit"
make -C "$dir" -j2 pr cc bfs sssp tc

for k in pr cc bfs sssp tc; do
    # The flags of GAP's own Makefile.
    ${CXX:-g++} -std=c++11 -O3 -Wall -fopenmp -I"$dir/src" \
        "-DKERNEL_$k" "-DKERNEL_FILE=\"$k.cc\"" "$here/gap_cell.cc" -o "$dir/gap_cell_$k"
done
echo "built GAP $(pin gap.describe) in $dir"
