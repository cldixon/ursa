#!/usr/bin/env bash
# The graph view's benchmark on a machine with a real GPU, in one command:
#
#   ursa-viz/bench/laptop.sh            # R-MAT and grid, 100K and 1M edges
#   ursa-viz/bench/laptop.sh --quick    # R-MAT at 100K edges alone
#   ursa-viz/bench/laptop.sh --dots     # the same as the first, drawn as a field of dots
#
# Builds ursa-viz for the web (or takes the build in PKG=, a directory with
# ursa_viz.js), then runs bench.ts in a headed Chrome over WebGPU, and prints
# the tables. The results go to bench/results-laptop.json (--dots: to
# bench/results-laptop-dots.json). Keep the window in
# front, the machine on power and nothing else busy until it is done.
#
# Needs bun and Chrome (CHROME=/path/to/it if it is not found); to build,
# rustup and wasm-bindgen of the version in Cargo.lock.
set -euo pipefail
viz=$(cd "$(dirname "$0")/.." && pwd)
repo=$(dirname "$viz")
cd "$repo"

die() { echo "laptop.sh: $*" >&2; exit 1; }
sizes=100k,1m graphs=rmat,grid query='' name=results-laptop
case "${1:-}" in
  "") ;;
  --quick) sizes=100k graphs=rmat ;;
  --dots) query=field=1 name=results-laptop-dots ;;
  *) die "unknown option $1 (there are --quick and --dots)" ;;
esac

command -v bun >/dev/null || die "bun is not installed: https://bun.sh"
if [[ -z ${CHROME:-} ]]; then
  for c in "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
    "$HOME/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
    /usr/bin/google-chrome /usr/bin/google-chrome-stable /usr/bin/chromium; do
    if [[ -x $c ]]; then CHROME=$c; break; fi
  done
fi
[[ -x ${CHROME:-} ]] || die "no Chrome found: set CHROME=/path/to/chrome"

if [[ -n ${PKG:-} ]]; then
  [[ -f $PKG/ursa_viz.js ]] || die "no ursa_viz.js in $PKG"
  if [[ ! $PKG -ef $viz/pkg ]]; then mkdir -p "$viz/pkg"; cp "$PKG"/ursa_viz* "$viz/pkg/"; fi
else
  want=$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"$/\1/p')
  have=$(wasm-bindgen --version 2>/dev/null | awk '{print $2}' || true)
  [[ $have == "$want" ]] || die "wasm-bindgen $want is needed (found: ${have:-none}): cargo install wasm-bindgen-cli --version $want --locked"
  rustup target add wasm32-unknown-unknown
  cargo build -p ursa-viz --features web --target wasm32-unknown-unknown --profile wasm-viz --locked
  wasm-bindgen --target web --no-typescript --out-dir "$viz/pkg" \
    "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/wasm-viz/ursa_viz.wasm"
fi

cd "$viz"
bun -e 'await import("playwright")' 2>/dev/null || bun add --no-save playwright@1.63.0
out=$viz/bench/$name.json
HEADED=${HEADED:-1} CHROME=$CHROME BACKENDS=webgpu GRAPHS=$graphs SIZES=$sizes MODES=multilevel NATIVE=0 QUERY=$query \
  bun tests/browser/bench.ts "$out"
echo
bun bench/report.ts "$out"
echo
echo "Written to $out"
