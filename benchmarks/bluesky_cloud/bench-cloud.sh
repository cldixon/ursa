#!/usr/bin/env bash
# Operate the Bluesky benchmark in AWS. See README.md.
#
#   bench-cloud.sh deploy                 create or update the stack (stack.yml)
#   bench-cloud.sh push [VERSION]         build the arm64 image with ursa VERSION, push to ECR
#   bench-cloud.sh upload-data DIR        copy the two data files from DIR to the bucket
#   bench-cloud.sh run [run.py args...]   run the benchmark as a Fargate task and wait
#   bench-cloud.sh results [RUN_ID]       download a run's results (default: the newest)
#   bench-cloud.sh ec2-up [TYPE] [spot] [--hours H]
#                                         start an instance for live work (default
#                                         r7g.4xlarge); it terminates itself after
#                                         H hours (default BENCH_MAX_HOURS, or 6)
#   bench-cloud.sh ec2-status             the instance: state, launch time, expiry, SSM
#   bench-cloud.sh ec2-exec [--timeout S] [--detach NAME] COMMAND...
#                                         run COMMAND on it as root over SSM, wait, print
#                                         its output, exit with its status. --detach NAME
#                                         starts it in the background (setsid nohup),
#                                         logging to /work/jobs/NAME.log, and returns
#   bench-cloud.sh ec2-connect            open a shell on it (SSM Session Manager; laptop)
#   bench-cloud.sh ec2-down               terminate it
#   bench-cloud.sh outputs                print the stack's outputs
#
# Any use case (usecases/<slug>/) on the same stack; SIZE is sample, mid or full:
#   bench-cloud.sh estimate --usecase SLUG --size SIZE [TYPE] [--hours H]
#                                         instance type, time limit, hours and cost;
#                                         reads files only, needs no AWS sign-in
#   bench-cloud.sh push --usecases [VERSION]
#                                         build and push the image with every use case
#                                         and the comparison engines
#   bench-cloud.sh upload-data --usecase SLUG --size SIZE DIR
#                                         copy DIR to s3://BUCKET/usecases/SLUG/SIZE/
#   bench-cloud.sh run --usecase SLUG --size SIZE [--hours H] [--compare] [run.py args...]
#                                         run it as a Fargate task and wait
#   bench-cloud.sh ec2-up --usecase SLUG --size SIZE [TYPE] [spot] [--hours H]
#                                         start the size's instance, with its data and image
#   bench-cloud.sh fetch-results --usecase SLUG [--size SIZE] [RUN_ID]
#                                         download a run's results (default: the newest);
#                                         fetch-results is another name for results
#
# --dry-run, before the command or among its arguments (for ec2-exec: right
# after it, as the rest may be your COMMAND), prints every aws and docker
# command instead of running it, with made-up answers. It needs no AWS sign-in.
#
# Settings (environment):
#   AWS_PROFILE      required: the profile to use. Nothing falls back to a default.
#   BENCH_ACCOUNT    required: the AWS account id you expect. Every command checks
#                    that AWS_PROFILE signs in to it, so a wrong profile never
#                    deploys or spends anything.
#   AWS_REGION       default us-east-1
#   BENCH_STACK      default ursa-bluesky-bench
#   URSA_VERSION     default 0.10.0 (push, and the run's image tag); no default
#                    with --usecase or --usecases
#   BENCH_RUN_ID     run: the results folder name (default: a UTC timestamp + version)
#   BENCH_STARTED_BY run: the task's startedBy tag (default bench-cloud)
#   BENCH_MAX_HOURS  ec2-up: the instance's time limit in hours (default 6)
#   BENCH_EXEC_TIMEOUT ec2-exec: seconds the command may run (default 600)
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)

# --dry-run, and `estimate`, touch no AWS account, so they need no credentials.
DRY_RUN='' args=()
[ "${1:-}" != --dry-run ] || { DRY_RUN=1; shift; }
if [ "${1:-}" = ec2-exec ]; then
    # What follows its options is the user's command: look only right after it.
    [ "${2:-}" != --dry-run ] || { DRY_RUN=1; shift 2; set -- ec2-exec "$@"; }
else
    for arg in "$@"; do
        if [ "$arg" = --dry-run ]; then DRY_RUN=1; else args+=("$arg"); fi
    done
    set -- ${args[@]+"${args[@]}"}
fi
if [ -n "$DRY_RUN" ] || [ "${1:-}" = estimate ]; then
    AWS_PROFILE=${AWS_PROFILE:-dry-run} BENCH_ACCOUNT=${BENCH_ACCOUNT:-000000000000}
fi

# A named profile, or credentials already in the environment (GitHub Actions'
# OIDC role); never whatever the default profile happens to be.
if [ -z "${AWS_ACCESS_KEY_ID:-}" ]; then
    : "${AWS_PROFILE:?set AWS_PROFILE to the profile to use}"
    export AWS_PROFILE
fi
: "${BENCH_ACCOUNT:?set BENCH_ACCOUNT to the AWS account id you expect}"
export AWS_REGION=${AWS_REGION:-us-east-1}
export AWS_PAGER=""
STACK=${BENCH_STACK:-ursa-bluesky-bench}
VERSION_GIVEN=${URSA_VERSION:-}
URSA_VERSION=${URSA_VERSION:-0.10.0}
IMAGE_TAG=ursa-$URSA_VERSION

die() { echo "bench-cloud: $*" >&2; exit 1; }
say() { echo "bench-cloud: $*" >&2; }

# shellcheck source=dry-run.sh
[ -z "$DRY_RUN" ] || . "$here/dry-run.sh"

# --- use cases ----------------------------------------------------------------

is_usecase() { # does the command line name a use case?
    local a
    for a in "$@"; do
        case "$a" in --usecase|--usecase=*) return 0 ;; esac
    done
    return 1
}

# Take --usecase, --size and --hours out of the arguments; the others go to REST.
usecase_args() {
    USECASE='' SIZE='' HOURS='' REST=()
    while [ $# -gt 0 ]; do
        case "$1" in
            --usecase) USECASE=${2:?usage: --usecase SLUG}; shift 2 ;;
            --usecase=*) USECASE=${1#*=}; shift ;;
            --size) SIZE=${2:?usage: --size sample|mid|full}; shift 2 ;;
            --size=*) SIZE=${1#*=}; shift ;;
            --hours) HOURS=${2:?usage: --hours H}; shift 2 ;;
            --hours=*) HOURS=${1#*=}; shift ;;
            *) REST+=("$1"); shift ;;
        esac
    done
    [ -n "$USECASE" ] || die "--usecase needs a slug, a directory name under usecases/"
}

# The size's settings: INSTANCE ("-" if usecase.toml names none) and HOURS.
# --hours wins over BENCH_MAX_HOURS, which wins over usecase.toml.
usecase_settings() { # usecase_settings [TYPE]
    local line
    [ -n "$SIZE" ] || die "--usecase needs --size sample, mid or full"
    line=$(python3 -I "$here/usecase_cloud.py" resolve "$USECASE" "$SIZE" \
        --type "${1:-}" --hours "${HOURS:-${BENCH_MAX_HOURS:-}}") || exit 1
    INSTANCE=${line% *} HOURS=${line#* }
}

usecase_estimate() {
    local type=$INSTANCE
    [ "$type" != - ] || type=''
    python3 -I "$here/usecase_cloud.py" estimate "$USECASE" "$SIZE" --type "$type" --hours "$HOURS"
}

# The use cases' image, which is not the Bluesky benchmark's: same repository,
# another tag. No default version: most use cases need a recent release.
usecase_image() {
    [ -n "$VERSION_GIVEN" ] || die "set URSA_VERSION to the released version to run (use cases have no default)"
    IMAGE_TAG=usecases-$URSA_VERSION
}

cmd_estimate() {
    is_usecase "$@" || die "usage: estimate --usecase SLUG --size SIZE [TYPE] [--hours H]"
    usecase_args "$@"
    [ "${#REST[@]}" -le 1 ] || die "estimate: unexpected arguments: ${REST[*]}"
    usecase_settings ${REST[@]+"${REST[@]}"}
    usecase_estimate
}

check_account() {
    local acct
    acct=$(aws sts get-caller-identity --query Account --output text) \
        || die "could not sign in (AWS_PROFILE=${AWS_PROFILE:-unset})"
    [ "$acct" = "$BENCH_ACCOUNT" ] \
        || die "these credentials (AWS_PROFILE=${AWS_PROFILE:-unset}) are account $acct, not BENCH_ACCOUNT=$BENCH_ACCOUNT; stopping"
}

out() { # out NAME: one stack output
    aws cloudformation describe-stacks --stack-name "$STACK" \
        --query "Stacks[0].Outputs[?OutputKey=='$1'].OutputValue" --output text
}

cmd_deploy() {
    # ECS needs its service-linked role to create a cluster with capacity
    # providers. An account that has never used ECS lacks it, and the stack
    # then fails at the cluster; create it first (an error means it exists).
    aws iam create-service-linked-role --aws-service-name ecs.amazonaws.com >/dev/null 2>&1 || true
    aws cloudformation deploy --stack-name "$STACK" --template-file "$here/stack.yml" \
        --capabilities CAPABILITY_IAM --no-fail-on-empty-changeset \
        --parameter-overrides "ImageTag=ursa-$URSA_VERSION" "$@"
    cmd_outputs
}

cmd_outputs() {
    aws cloudformation describe-stacks --stack-name "$STACK" \
        --query 'Stacks[0].Outputs[].[OutputKey,OutputValue]' --output table
}

# The use cases' image: benchmarks/compare/Dockerfile, with usecases/ and
# benchmarks/compare/ as this checkout has them, staged without local output.
push_usecases() {
    local version=${1:-$VERSION_GIVEN} repo ctx
    [ -n "$version" ] || die "usage: push --usecases VERSION (or set URSA_VERSION)"
    repo=$(out RepositoryUri)
    aws ecr get-login-password | docker login --username AWS --password-stdin "${repo%%/*}"
    ctx=$(mktemp -d)
    tar -C "$here/../.." -cf - --exclude=__pycache__ --exclude=.ruff_cache --exclude=results \
        --exclude='usecases/*/out' usecases benchmarks/compare | tar -C "$ctx" -xf -
    docker build --platform linux/arm64 --build-arg "URSA_VERSION=$version" \
        -f "$ctx/benchmarks/compare/Dockerfile" -t "$repo:usecases-$version" "$ctx"
    rm -rf "$ctx"
    docker push "$repo:usecases-$version"
    say "pushed $repo:usecases-$version"
}

cmd_push() {
    if [ "${1:-}" = --usecases ]; then shift; push_usecases "$@"; return; fi
    local version=${1:-$URSA_VERSION} repo
    repo=$(out RepositoryUri)
    aws ecr get-login-password | docker login --username AWS --password-stdin "${repo%%/*}"
    # The build context is this directory plus the shared runner run.py imports
    # (usecases/_runner/ursa_runner.py), staged together.
    local ctx
    ctx=$(mktemp -d)
    cp "$here/Dockerfile" "$here/run.py" "$here/smoke_data.py" \
        "$here/../../usecases/_runner/ursa_runner.py" "$ctx/"
    docker build --platform linux/arm64 --build-arg "URSA_VERSION=$version" \
        -t "$repo:ursa-$version" "$ctx"
    rm -rf "$ctx"
    docker push "$repo:ursa-$version"
    say "pushed $repo:ursa-$version"
}

upload_usecase_data() {
    usecase_args "$@"
    local dir=${REST[0]:-}
    [ -n "$dir" ] || die "usage: upload-data --usecase SLUG --size SIZE DIR"
    usecase_settings
    [ "$SIZE" != sample ] || die "the sample is in the image; there is nothing to upload"
    [ -d "$dir" ] || die "$dir is not a directory"
    aws s3 cp --recursive "$dir" "s3://$(out Bucket)/usecases/$USECASE/$SIZE/"
}

cmd_upload_data() {
    if is_usecase "$@"; then upload_usecase_data "$@"; return; fi
    local dir=${1:?usage: upload-data DIR} bucket
    bucket=$(out Bucket)
    for f in deidentified_follows_edgelist.parquet deidentified_nodes.csv.gz; do
        [ -f "$dir/$f" ] || die "$dir/$f not found"
        aws s3 cp "$dir/$f" "s3://$bucket/data/$f"
    done
}

# Register a task definition revision that runs $IMAGE_TAG, print its ARN. Only
# the image changes: a revision starts from the newest one, so a size or a
# setting changed here would carry over into later Bluesky runs.
task_definition() {
    local family repo td
    family=$(out TaskFamily)
    repo=$(out RepositoryUri)
    td=$(aws ecs describe-task-definition --task-definition "$family" --query taskDefinition)
    python3 -I -c '
import json, sys
td = json.loads(sys.argv[1])
td["containerDefinitions"][0]["image"] = sys.argv[2]
keep = ("family", "taskRoleArn", "executionRoleArn", "networkMode", "containerDefinitions",
        "requiresCompatibilities", "cpu", "memory", "ephemeralStorage", "runtimePlatform")
print(json.dumps({k: td[k] for k in keep if k in td}))
' "$td" "$repo:$IMAGE_TAG" > "${TMPDIR:-/tmp}/bench-td.json"
    aws ecs register-task-definition --cli-input-json "file://${TMPDIR:-/tmp}/bench-td.json" \
        --query taskDefinition.taskDefinitionArn --output text
}

# run --usecase: print the estimate, then the same Fargate task as `run`, with
# the use cases' image and its arguments. The task ends itself at the time limit
# (cloud.py --max-hours): the reaper sees only EC2 instances.
run_usecase() {
    local bucket run_id hard data=()
    usecase_args "$@"
    usecase_image
    usecase_settings
    usecase_estimate >&2
    hard=$(out ReaperHardMaxHours 2>/dev/null || true)
    python3 -I -c '
import sys
hours, hard = sys.argv[1:]
if hard not in ("", "None") and float(hours) > float(hard):
    sys.exit(f"bench-cloud: --hours {hours} is over the stack hard maximum ({hard} h)")
' "$HOURS" "$hard" || exit 1
    bucket=$(out Bucket)
    [ "$SIZE" = sample ] || data=(--data "s3://$bucket/usecases/$USECASE/$SIZE")
    run_id=$USECASE/${BENCH_RUN_ID:-$(date -u +%Y%m%dT%H%M%SZ)-$SIZE-ursa-$URSA_VERSION}
    # The caller's options first: the last one wins, so none can lift the limit.
    run_task "$bucket" "$run_id" ${REST[@]+"${REST[@]}"} \
        --usecase "$USECASE" --size "$SIZE" ${data[@]+"${data[@]}"} \
        --work /work/run --results "s3://$bucket/results/$run_id" --max-hours "$HOURS"
}

cmd_run() {
    if is_usecase "$@"; then run_usecase "$@"; return; fi
    local bucket run_id
    bucket=$(out Bucket)
    run_id=${BENCH_RUN_ID:-$(date -u +%Y%m%dT%H%M%SZ)-ursa-$URSA_VERSION}
    run_task "$bucket" "$run_id" --data "s3://$bucket/data" --work /work/run \
        --results "s3://$bucket/results/$run_id" "$@"
}

# Run the image with these arguments as a Fargate task, wait, fetch the results.
run_task() { # run_task BUCKET RUN_ID ARGS...
    local bucket=$1 run_id=$2 td task overrides status code
    shift 2
    td=$(task_definition)
    overrides=$(python3 -I -c '
import json, sys
print(json.dumps({"containerOverrides": [{"name": "bench", "command": sys.argv[1:]}]}))
' "$@")
    task=$(aws ecs run-task --cluster "$(out Cluster)" --task-definition "$td" \
        --launch-type FARGATE --count 1 --started-by "${BENCH_STARTED_BY:-bench-cloud}" \
        --network-configuration "awsvpcConfiguration={subnets=[$(out Subnets)],securityGroups=[$(out SecurityGroup)],assignPublicIp=ENABLED}" \
        --overrides "$overrides" --query 'tasks[0].taskArn' --output text)
    [ -n "$task" ] && [ "$task" != None ] || die "run-task started no task"
    say "started $task (run $run_id); results go to s3://$bucket/results/$run_id/"
    trap 'say "stopping $task"; aws ecs stop-task --cluster "$(out Cluster)" --task "$task" >/dev/null; exit 130' INT TERM
    while :; do
        status=$(aws ecs describe-tasks --cluster "$(out Cluster)" --tasks "$task" \
            --query 'tasks[0].lastStatus' --output text)
        say "$(date -u +%H:%M:%S) $status"
        [ "$status" = STOPPED ] && break
        sleep 30
    done
    trap - INT TERM
    code=$(aws ecs describe-tasks --cluster "$(out Cluster)" --tasks "$task" \
        --query 'tasks[0].[containers[0].exitCode,stoppedReason]' --output text)
    say "stopped: $code"
    cmd_results "$run_id" || true
    case "$code" in 0*) ;; *) exit 1 ;; esac
}

# results --usecase: the run ids are SLUG/RUN_ID, under results/ like the others.
usecase_results() {
    local bucket run_id
    usecase_args "$@"
    [ -d "$here/../../usecases/$USECASE" ] || die "no use case '$USECASE'"
    run_id=${REST[0]:-}
    if [ -z "$run_id" ]; then
        bucket=$(out Bucket)
        run_id=$(aws s3api list-objects-v2 --bucket "$bucket" --prefix "results/$USECASE/" --output json \
            | python3 -I "$here/usecase_cloud.py" newest "$USECASE" "$SIZE")
        [ -n "$run_id" ] || die "no ${SIZE:+$SIZE }runs in s3://$bucket/results/$USECASE/"
    fi
    cmd_results "$USECASE/$run_id"
}

# Drop the use cases' folders (results/SLUG/) from a list of prefixes under
# results/: the newest Bluesky run is the last of what is left.
not_usecases() {
    local prefix slug
    while read -r prefix; do
        slug=${prefix#results/}; slug=${slug%/}
        if [ -z "$slug" ] || [ ! -d "$here/../../usecases/$slug" ]; then printf '%s\n' "$prefix"; fi
    done
}

cmd_results() {
    if is_usecase "$@"; then usecase_results "$@"; return; fi
    local bucket run_id=${1:-} dest
    bucket=$(out Bucket)
    if [ -z "$run_id" ]; then
        run_id=$(aws s3api list-objects-v2 --bucket "$bucket" --prefix results/ --delimiter / \
            --query 'CommonPrefixes[].Prefix' --output text | tr '\t' '\n' | not_usecases | sort | tail -1)
        run_id=${run_id#results/}; run_id=${run_id%/}
    fi
    [ -n "$run_id" ] || die "no runs in s3://$bucket/results/"
    dest="$here/results/$run_id"
    [ -n "$DRY_RUN" ] || mkdir -p "$dest"
    aws s3 cp --recursive --only-show-errors "s3://$bucket/results/$run_id/" "$dest/"
    [ -f "$dest/summary.md" ] && cat "$dest/summary.md"
    say "results in $dest"
}

instance_id() {
    aws ec2 describe-instances \
        --filters "Name=tag:ursa-bench,Values=$STACK" "Name=instance-state-name,Values=pending,running,stopping,stopped" \
        --query 'Reservations[].Instances[0].InstanceId' --output text
}

require_instance() {
    local id
    id=$(instance_id)
    [ -n "$id" ] && [ "$id" != None ] || die "no instance is up"
    echo "$id"
}

cmd_ec2_up() {
    local type=r7g.4xlarge market='' hours=${BENCH_MAX_HOURS:-6} hard ami subnet existing expires spot=()
    # shellcheck disable=SC2016  # the instance expands the date, not this script
    local title='Bluesky benchmark' run_args='--data /work/data --work /work/run --results s3://@BUCKET@/results/ec2-$(date -u +%Y%m%dT%H%M%SZ)'
    local copy='aws s3 cp --region @REGION@ --recursive s3://@BUCKET@/data/ /work/data/'
    if is_usecase "$@"; then
        usecase_args "$@"
        usecase_image
        set -- ${REST[@]+"${REST[@]}"}
        type=''
    fi
    while [ $# -gt 0 ]; do
        case "$1" in
            --hours) hours=${2:?usage: --hours H}; shift 2 ;;
            --hours=*) hours=${1#--hours=}; shift ;;
            spot) market=spot; shift ;;
            -*) die "ec2-up: unknown option $1" ;;
            *) type=$1; shift ;;
        esac
    done
    if [ -n "${USECASE:-}" ]; then
        usecase_settings "$type"
        [ "$INSTANCE" != - ] || die "usecase.toml has no instance type for $USECASE $SIZE; add it, or pass a TYPE"
        type=$INSTANCE hours=$HOURS title="use case ($USECASE, $SIZE)"
        run_args="--usecase $USECASE --size $SIZE --work /work/run --results s3://@BUCKET@/results/$USECASE/\$(date -u +%Y%m%dT%H%M%SZ)-$SIZE-ursa-@VERSION@"
        copy="aws s3 cp --region @REGION@ --recursive s3://@BUCKET@/usecases/$USECASE/$SIZE/ /work/data/"
        if [ "$SIZE" = sample ]; then
            copy='echo "the sample is in the image: no data to copy"'
        else
            run_args="--data /work/data $run_args"
        fi
        usecase_estimate >&2
    fi
    existing=$(instance_id)
    [ -z "$existing" ] || [ "$existing" = None ] || die "instance $existing is already up (ec2-down first)"
    # The time limit: an expiry tag set at launch (the operator policy cannot
    # change it later) and a shutdown the user data schedules for that time.
    hard=$(out ReaperHardMaxHours 2>/dev/null || true)
    expires=$(python3 -I -c '
import datetime as dt, sys
try:
    hours = float(sys.argv[1])
except ValueError:
    sys.exit(f"ec2-up: --hours {sys.argv[1]!r} is not a number")
if not 0 < hours:
    sys.exit("ec2-up: --hours must be positive")
if sys.argv[2] not in ("", "None") and hours > float(sys.argv[2]):
    sys.exit(f"ec2-up: --hours {hours:g} is over the reaper hard maximum ({sys.argv[2]} h)")
t = dt.datetime.now(dt.timezone.utc) + dt.timedelta(hours=hours)
print(t.strftime("%Y-%m-%dT%H:%M:%SZ"))
' "$hours" "$hard") || exit 1
    ami=$(aws ssm get-parameter --name /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-arm64 \
        --query Parameter.Value --output text)
    subnet=$(out Subnets); subnet=${subnet%%,*}
    [ "$market" = spot ] && spot=(--instance-market-options 'MarketType=spot,SpotOptions={SpotInstanceType=one-time,InstanceInterruptionBehavior=terminate}')
    # A gp3 volume for /work (data + stored indexes), Docker, and the image.
    aws ec2 run-instances --image-id "$ami" --instance-type "$type" --count 1 \
        --subnet-id "$subnet" --security-group-ids "$(out SecurityGroup)" \
        --iam-instance-profile "Name=$(out InstanceProfile)" \
        --metadata-options HttpTokens=required \
        --instance-initiated-shutdown-behavior terminate \
        --block-device-mappings 'DeviceName=/dev/xvda,Ebs={VolumeSize=250,VolumeType=gp3,Throughput=500,Iops=6000,DeleteOnTermination=true}' \
        --tag-specifications "ResourceType=instance,Tags=[{Key=ursa-bench,Value=$STACK},{Key=ursa-bench-expires,Value=$expires},{Key=Name,Value=$STACK-live}]" \
        --user-data "$(sed -e "s|@TITLE@|$title|g" -e "s|@COPY_DATA@|$copy|g" \
            -e "s|@RUN_ARGS@|$run_args|g" -e "s|@TAG@|$IMAGE_TAG|g" -e "s|@REPO@|$(out RepositoryUri)|g" -e "s|@BUCKET@|$(out Bucket)|g" \
            -e "s|@VERSION@|$URSA_VERSION|g" -e "s|@REGION@|$AWS_REGION|g" \
            -e "s|@EXPIRES@|$expires|g" "$here/ec2-user-data.sh")" \
        ${spot[@]+"${spot[@]}"} --query 'Instances[0].[InstanceId,InstanceType]' --output text
    say "starting; it terminates itself at $expires ($hours h)"
    say "give it a few minutes, then: bench-cloud.sh ec2-exec 'cloud-init status --wait' (or ec2-connect)"
    say "it costs money every hour it runs: bench-cloud.sh ec2-down when done"
}

cmd_ec2_status() {
    local id
    aws ec2 describe-instances \
        --filters "Name=tag:ursa-bench,Values=$STACK" "Name=instance-state-name,Values=pending,running,shutting-down,stopping,stopped" \
        --query "Reservations[].Instances[].{Id:InstanceId,Type:InstanceType,State:State.Name,Launched:LaunchTime,Expires:Tags[?Key=='ursa-bench-expires']|[0].Value}" \
        --output table
    id=$(instance_id)
    [ -n "$id" ] && [ "$id" != None ] || { say "no instance is up"; return; }
    say "SSM agent: $(aws ssm describe-instance-information --filters "Key=InstanceIds,Values=$id" \
        --query 'InstanceInformationList[0].PingStatus' --output text)"
}

# Wait until the instance's SSM agent is online (a fresh instance takes a minute or two).
wait_ssm() {
    local id=$1 i ping
    for i in $(seq 1 60); do
        ping=$(aws ssm describe-instance-information --filters "Key=InstanceIds,Values=$id" \
            --query 'InstanceInformationList[0].PingStatus' --output text 2>/dev/null || true)
        [ "$ping" = Online ] && return 0
        [ "$i" = 1 ] && say "waiting for the SSM agent on $id"
        sleep 10
    done
    die "the SSM agent on $id is not online after 10 minutes"
}

# Run a command on the instance through SSM Run Command (no SSH, no session),
# wait for it, print its output and exit with its status. SSM returns at most
# the first 24,000 characters of stdout and 8,000 of stderr; for more, write to
# a file and tail it. --detach NAME starts the command in its own session
# (setsid nohup), so it outlives the SSM command and this machine, and returns.
cmd_ec2_exec() {
    local timeout=${BENCH_EXEC_TIMEOUT:-600} detach='' id script b64 params cid status inv deadline rc=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --timeout) timeout=${2:?usage: --timeout SECONDS}; shift 2 ;;
            --detach) detach=${2:?usage: --detach NAME}; shift 2 ;;
            --) shift; break ;;
            *) break ;;
        esac
    done
    [ $# -gt 0 ] || die "usage: ec2-exec [--timeout SECONDS] [--detach NAME] COMMAND..."
    case "$timeout" in ''|*[!0-9]*) die "--timeout takes whole seconds" ;; esac
    script="$*"
    if [ -n "$detach" ]; then
        case "$detach" in *[!A-Za-z0-9._-]*) die "--detach NAME: letters, digits, '.', '_' and '-' only" ;; esac
        # Ship the command as base64, so its quoting survives; record its exit
        # status next to its log.
        b64=$(printf '%s\n' "$script" | base64 | tr -d '\n')
        script="set -e
mkdir -p /work/jobs
echo $b64 | base64 -d > /work/jobs/$detach.sh
rm -f /work/jobs/$detach.exit
cd /work
setsid nohup bash -c 'bash /work/jobs/$detach.sh; echo \$? > /work/jobs/$detach.exit' > /work/jobs/$detach.log 2>&1 < /dev/null &
echo \"started $detach (pid \$!): log /work/jobs/$detach.log; exit status in /work/jobs/$detach.exit when done\""
    fi
    # SSM runs the command as root with almost no environment: no HOME, and a
    # short PATH. Tools that need a home (rustup, cargo, pip --user, git config)
    # fail without one. Set both first; a detached job inherits them.
    script="export HOME=/root USER=root PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
$script"
    id=$(require_instance)
    wait_ssm "$id"
    params=$(python3 -I -c 'import json, sys; print(json.dumps({"commands": [sys.argv[1]], "executionTimeout": [sys.argv[2]]}))' \
        "$script" "$timeout")
    cid=$(aws ssm send-command --instance-ids "$id" --document-name AWS-RunShellScript \
        --comment "bench-cloud ec2-exec" --parameters "$params" --query Command.CommandId --output text)
    deadline=$(( $(date +%s) + timeout + 120 ))
    while :; do
        sleep 2
        status=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$id" \
            --query Status --output text 2>/dev/null || echo Pending)
        case "$status" in Pending|InProgress|Delayed) ;; *) break ;; esac
        [ "$(date +%s)" -lt "$deadline" ] || die "command $cid is still $status after ${timeout}s"
    done
    inv=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$id" --output json)
    python3 -I -c '
import json, sys
inv = json.loads(sys.argv[1])
sys.stdout.write(inv.get("StandardOutputContent") or "")
sys.stderr.write(inv.get("StandardErrorContent") or "")
code = inv.get("ResponseCode", -1)
status, cid = inv.get("Status"), inv.get("CommandId")
print(f"bench-cloud: {status}, exit status {code} (command {cid})", file=sys.stderr)
sys.exit(code if 0 <= code < 256 else 1)
' "$inv" || rc=$?
    exit "$rc"
}

cmd_ec2_connect() {
    local id
    id=$(require_instance)
    aws ssm start-session --target "$id"
}

cmd_ec2_down() {
    local id
    id=$(instance_id)
    [ -n "$id" ] && [ "$id" != None ] || { say "no instance is up"; return; }
    aws ec2 terminate-instances --instance-ids "$id" --query 'TerminatingInstances[0].CurrentState.Name' --output text
}

sub=${1:-}
[ -n "$sub" ] || { sed -n '2,/^set -euo/p' "$0" | sed '$d'; exit 2; }
shift
if [ "$sub" = estimate ]; then cmd_estimate "$@"; exit; fi
check_account
case "$sub" in
    deploy) cmd_deploy "$@" ;;
    outputs) cmd_outputs ;;
    push) cmd_push "$@" ;;
    upload-data) cmd_upload_data "$@" ;;
    run) cmd_run "$@" ;;
    results|fetch-results) cmd_results "$@" ;;
    ec2-up) cmd_ec2_up "$@" ;;
    ec2-status) cmd_ec2_status ;;
    ec2-exec) cmd_ec2_exec "$@" ;;
    ec2-connect) cmd_ec2_connect ;;
    ec2-down) cmd_ec2_down ;;
    *) die "unknown command '$sub'" ;;
esac
