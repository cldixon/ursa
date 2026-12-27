#!/bin/bash
# Benchmark round 10, on the instance `bench-cloud.sh ec2-up` starts: install
# Rust, build ursa at COMMIT, run every step of steps10.py, and send the results
# to the bucket. Start it detached (README.md here has the commands).
#
#   round10.sh COMMIT [measure10.py options, such as --only 'string.*' or --retry]
#   round10.sh --dry-run COMMIT          print what it would do and every step
#
# It can be started again after any stop: what is built is not built again, and a
# step that has a result does not run again. Two cannot run at once.
#
# Environment (all optional on the instance):
#   BUCKET     the stack's bucket (default: the one bench-finish uploads to)
#   RUN_ID     the folder under results/ (default round10-<commit>)
#   FINISH     1: when all steps are done, wait 10 minutes, then bench-finish: a last
#              upload, and the instance terminates. A build that fails does not do it.
#   WORK       default /work/r10; DATA, default /work/data; REPO_URL
#   WIDE_IDS   1: after the build, run ursa-sql's two ignored wide_ids tests
set -uo pipefail

dry=''
[ "${1:-}" != --dry-run ] || { dry=1; shift; }
commit=${1:?usage: round10.sh [--dry-run] COMMIT [measure10.py options]}
shift
here=$(cd "$(dirname "$0")" && pwd)
WORK=${WORK:-/work/r10}
DATA=${DATA:-/work/data}
REPO_URL=${REPO_URL:-https://github.com/cldixon/ursa.git}
RUST=1.97.0
RUN_ID=${RUN_ID:-round10-${commit:0:9}}
BUCKET=${BUCKET:-$(sed -n 's|^dest=s3://\([^/]*\)/.*|\1|p' /usr/local/bin/bench-finish 2>/dev/null)}
export AWS_REGION=${AWS_REGION:-$(sed -n 's|.*--region \([a-z0-9-]*\) .*|\1|p' /usr/local/bin/bench-finish 2>/dev/null | head -1)}
export AWS_REGION=${AWS_REGION:-us-east-1} AWS_PAGER=''
export HOME=${HOME:-/root} CARGO_INCREMENTAL=0
export PATH=$HOME/.cargo/bin:$PATH
repo=$WORK/ursa
bin=$WORK/bin/ursa-${commit:0:9}
out=$WORK/out

say() { echo "$(date -u +%FT%TZ) round10: $*"; }
die() { say "$*"; upload; exit 1; }

upload() {
    [ -n "$BUCKET" ] || return 0
    timeout 600 aws s3 sync --only-show-errors "$out" "s3://$BUCKET/results/$RUN_ID" \
        || say "an upload failed"
}

if [ -n "$dry" ]; then
    say "would build $commit with Rust $RUST into $bin, then run in $WORK"
    if [ -n "$BUCKET" ]; then known='BUCKET is known'; else known='BUCKET is not set: no upload'; fi
    say "results go to results/$RUN_ID/ in the bucket ($known)"
    [ -d "$repo/.git" ] || repo=$here/../../..  # before a build: this checkout's steps
    exec python3.11 "$here/measure10.py" --repo "$repo" --ursa "$bin" \
        --raw "$DATA" --work "$WORK" --dry-run "$@"
fi

mkdir -p "$out" "$WORK/bin"
exec 9>"$WORK/lock"
flock -n 9 || { say "another round10.sh is running"; exit 1; }
[ -n "$BUCKET" ] || say "no BUCKET: results stay in $out"
for f in deidentified_follows_edgelist.parquet deidentified_nodes.csv.gz; do
    [ -s "$DATA/$f" ] || die "$DATA/$f is missing: has the first boot finished? (cloud-init status --wait)"
done

# --- tools and the build --------------------------------------------------------

need=''
for tool in cmake gcc g++ git python3.11 vmstat /usr/bin/time; do
    command -v "$tool" >/dev/null || need="$need $tool"
done
if [ -n "$need" ]; then
    timeout 900 dnf install -y -q git gcc gcc-c++ make cmake perl time python3.11 procps-ng \
        >"$out/dnf.log" 2>&1 || die "dnf install failed: $(tail -3 "$out/dnf.log")"
fi
if [ ! -x "$bin" ]; then
    if ! rustc +$RUST --version >/dev/null 2>&1; then
        say "installing Rust $RUST"
        curl -fsSL --retry 3 https://sh.rustup.rs -o "$WORK/rustup.sh" || die "no rustup"
        timeout 900 sh "$WORK/rustup.sh" -y -q --profile minimal --default-toolchain $RUST \
            >"$out/rustup.log" 2>&1 || die "rustup failed: $(tail -3 "$out/rustup.log")"
    fi
    if [ ! -d "$repo/.git" ]; then
        timeout 900 git clone -q "$REPO_URL" "$repo" || die "git clone failed"
    fi
    git -C "$repo" cat-file -e "$commit^{commit}" 2>/dev/null \
        || timeout 300 git -C "$repo" fetch -q origin "$commit" || die "no commit $commit"
    git -C "$repo" checkout -q --detach "$commit" || die "git checkout failed"
    say "building $commit"
    t0=$(date +%s)
    (cd "$repo" && timeout 3600 cargo "+$RUST" build --release --locked -p ursa-cli) \
        >"$out/build.log" 2>&1 || die "the build failed: $(tail -5 "$out/build.log")"
    cp "$repo/target/release/ursa" "$bin" || die "no binary"
    echo "{\"commit\": \"$commit\", \"build_s\": $(($(date +%s) - t0))}" >"$out/build.json"
    # String ids past 2 GiB at their real size (URSA-45): two tests that the CI
    # machines have no room for. Their outcome is a file of the results; it does
    # not stop the run.
    if [ "${WIDE_IDS:-}" = 1 ]; then
        say "running the wide id tests"
        t0=$(date +%s)
        (cd "$repo" && timeout 2700 cargo "+$RUST" test --release --locked -p ursa-sql \
            --test wide_ids -- --ignored --nocapture) >"$out/wide_ids.log" 2>&1
        echo "{\"status\": $?, \"wall_s\": $(($(date +%s) - t0))}" >"$out/wide_ids.json"
        say "wide id tests: $(cat "$out/wide_ids.json")"
        upload
    fi
    rm -rf "$repo/target"  # about 10 GB, which the indexes need more
fi
"$bin" --version || die "$bin does not run"
{ lscpu; free -b; df -B1 "$WORK"; uname -a; cat /etc/os-release; } >"$out/host.txt" 2>&1

# --- the steps --------------------------------------------------------------------

# What the whole machine did, a line every 10 s, to read beside results.jsonl.
vmstat -t -w 10 >>"$out/vmstat.log" 2>/dev/null 9>&- &
watcher=$!
trap 'kill $watcher 2>/dev/null' EXIT

python3.11 "$here/measure10.py" --repo "$repo" --ursa "$bin" --raw "$DATA" --work "$WORK" \
    ${BUCKET:+--dest "s3://$BUCKET/results/$RUN_ID"} "$@" 2>&1 9>&- | tee -a "$out/round10.log"
rc=${PIPESTATUS[0]}
kill $watcher 2>/dev/null
upload
say "measure10.py ended with status $rc"
if [ "$rc" = 0 ] && [ "${FINISH:-}" = 1 ]; then
    say "all steps have a result; the instance ends in 10 minutes (to stop that: kill $$)"
    sleep 600
    bench-finish "$RUN_ID" "$out"
fi
exit "$rc"
