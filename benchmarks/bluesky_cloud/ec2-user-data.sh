#!/bin/bash
# First boot of the live-work instance (bench-cloud.sh ec2-up fills in @...@).
# Schedules the instance's own end, installs Docker and the AWS CLI, pulls the
# benchmark image, copies the data to /work, and installs the same ursa natively.
set -uxo pipefail

# 1. The time limit, before anything that can fail. ec2-up launched with
#    --instance-initiated-shutdown-behavior terminate, so this shutdown
#    terminates the instance. (The stack's reaper is the second layer.)
expires=@EXPIRES@
expires_s=$(date -u -d "$expires" +%s 2>/dev/null || echo 0)
if [ "$expires_s" -gt 0 ]; then
    mins=$(( (expires_s - $(date -u +%s)) / 60 ))
    [ "$mins" -ge 1 ] || mins=1
else
    mins=360  # unreadable expiry: fall back to 6 hours
fi
shutdown -h "+$mins" "ursa-bench: time limit $expires" || shutdown -h +360 || true

# 2. bench-finish: upload a run's results, then shut down (and so terminate).
cat > /usr/local/bin/bench-finish <<'EOF'
#!/bin/bash
# bench-finish RUN_ID [DIR]: copy DIR (default /work/full/out) and the detached
# jobs' logs (/work/jobs) to s3://@BUCKET@/results/RUN_ID/, then shut down; the
# instance terminates. If the upload fails, it stays up (until its time limit),
# so the results can still be fetched.
set -uo pipefail
run_id=${1:?usage: bench-finish RUN_ID [DIR]}
dir=${2:-/work/full/out}
dest=s3://@BUCKET@/results/$run_id
for attempt in 1 2 3; do
    if aws s3 cp --region @REGION@ --recursive --only-show-errors "$dir" "$dest/"; then
        [ -d /work/jobs ] && aws s3 cp --region @REGION@ --recursive --only-show-errors \
            --exclude '*' --include '*.log' --include '*.exit' /work/jobs "$dest/jobs/"
        echo "bench-finish: $dir is in $dest/; shutting down"
        shutdown -h now
        exit 0
    fi
    echo "bench-finish: upload attempt $attempt failed" >&2
    sleep 30
done
echo "bench-finish: could not upload $dir; staying up until the time limit" >&2
exit 1
EOF
chmod 755 /usr/local/bin/bench-finish

# 3. The rest.
set -e
dnf install -y docker
systemctl enable --now docker
usermod -aG docker ssm-user 2>/dev/null || true

mkdir -p /work/data
chmod 1777 /work
aws s3 cp --region @REGION@ --recursive s3://@BUCKET@/data/ /work/data/

aws ecr get-login-password --region @REGION@ | docker login --username AWS --password-stdin "$(echo @REPO@ | cut -d/ -f1)"
docker pull "@REPO@:ursa-@VERSION@" || echo "image @REPO@:ursa-@VERSION@ not pushed yet"

curl -fsSL https://ursagraph.dev/install.sh | URSA_VERSION=@VERSION@ URSA_INSTALL_DIR=/usr/local/bin sh

# run.py needs Python 3.10+; Amazon Linux 2023's python3 is 3.9.
dnf install -y python3.11 || echo "python3.11 not installed"

cat > /etc/motd <<'EOF'
Ursa Bluesky benchmark instance. Data: /work/data. It terminates itself at
@EXPIRES@ (tag ursa-bench-expires). Run `bench-cloud.sh ec2-down` when done.

  ursa /work/bsky.ursa                                  # interactive
  docker run --rm -v /work:/work @REPO@:ursa-@VERSION@ \
    --data /work/data --work /work/run --results s3://@BUCKET@/results/ec2-$(date -u +%Y%m%dT%H%M%SZ)
  bench-finish RUN_ID [DIR]                             # results to S3, then terminate
EOF
