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
# Settings (environment):
#   AWS_PROFILE      required: the profile to use. Nothing falls back to a default.
#   BENCH_ACCOUNT    required: the AWS account id you expect. Every command checks
#                    that AWS_PROFILE signs in to it, so a wrong profile never
#                    deploys or spends anything.
#   AWS_REGION       default us-east-1
#   BENCH_STACK      default ursa-bluesky-bench
#   URSA_VERSION     default 0.10.0 (push, and the run's image tag)
#   BENCH_RUN_ID     run: the results folder name (default: a UTC timestamp + version)
#   BENCH_STARTED_BY run: the task's startedBy tag (default bench-cloud)
#   BENCH_MAX_HOURS  ec2-up: the instance's time limit in hours (default 6)
#   BENCH_EXEC_TIMEOUT ec2-exec: seconds the command may run (default 600)
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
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
URSA_VERSION=${URSA_VERSION:-0.10.0}

die() { echo "bench-cloud: $*" >&2; exit 1; }
say() { echo "bench-cloud: $*" >&2; }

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

cmd_push() {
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

cmd_upload_data() {
    local dir=${1:?usage: upload-data DIR} bucket
    bucket=$(out Bucket)
    for f in deidentified_follows_edgelist.parquet deidentified_nodes.csv.gz; do
        [ -f "$dir/$f" ] || die "$dir/$f not found"
        aws s3 cp "$dir/$f" "s3://$bucket/data/$f"
    done
}

# Register a task definition revision that runs ursa-$URSA_VERSION, print its ARN.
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
' "$td" "$repo:ursa-$URSA_VERSION" > "${TMPDIR:-/tmp}/bench-td.json"
    aws ecs register-task-definition --cli-input-json "file://${TMPDIR:-/tmp}/bench-td.json" \
        --query taskDefinition.taskDefinitionArn --output text
}

cmd_run() {
    local bucket run_id td task overrides status code
    bucket=$(out Bucket)
    run_id=${BENCH_RUN_ID:-$(date -u +%Y%m%dT%H%M%SZ)-ursa-$URSA_VERSION}
    td=$(task_definition)
    overrides=$(python3 -I -c '
import json, sys
bucket, run_id, extra = sys.argv[1], sys.argv[2], sys.argv[3:]
cmd = ["--data", f"s3://{bucket}/data", "--work", "/work/run",
       "--results", f"s3://{bucket}/results/{run_id}"] + extra
print(json.dumps({"containerOverrides": [{"name": "bench", "command": cmd}]}))
' "$bucket" "$run_id" "$@")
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

cmd_results() {
    local bucket run_id=${1:-} dest
    bucket=$(out Bucket)
    if [ -z "$run_id" ]; then
        run_id=$(aws s3api list-objects-v2 --bucket "$bucket" --prefix results/ --delimiter / \
            --query 'CommonPrefixes[].Prefix' --output text | tr '\t' '\n' | sort | tail -1)
        run_id=${run_id#results/}; run_id=${run_id%/}
    fi
    [ -n "$run_id" ] || die "no runs in s3://$bucket/results/"
    dest="$here/results/$run_id"
    mkdir -p "$dest"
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
    local type=r7g.4xlarge market='' hours=${BENCH_MAX_HOURS:-6} hard ami subnet existing expires userdata repo bucket spot=()
    while [ $# -gt 0 ]; do
        case "$1" in
            --hours) hours=${2:?usage: --hours H}; shift 2 ;;
            --hours=*) hours=${1#--hours=}; shift ;;
            spot) market=spot; shift ;;
            -*) die "ec2-up: unknown option $1" ;;
            *) type=$1; shift ;;
        esac
    done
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
    # The user data schedules the shutdown, so never launch without it: a
    # missing file or a failed stack lookup would otherwise go unnoticed in
    # the $(...) below and start an instance with no time limit of its own.
    [ -r "$here/ec2-user-data.sh" ] || die "ec2-up: $here/ec2-user-data.sh not found; run bench-cloud.sh from its directory in the repo"
    repo=$(out RepositoryUri) && bucket=$(out Bucket) || die "ec2-up: could not read the stack's outputs"
    userdata=$(sed -e "s|@REPO@|$repo|g" -e "s|@BUCKET@|$bucket|g" \
        -e "s|@VERSION@|$URSA_VERSION|g" -e "s|@REGION@|$AWS_REGION|g" \
        -e "s|@EXPIRES@|$expires|g" "$here/ec2-user-data.sh") || die "ec2-up: could not render the user data"
    case "$userdata" in
        *"$expires"*) ;;
        *) die "ec2-up: the user data does not carry the expiry $expires; not launching" ;;
    esac
    case "$userdata" in *@REPO@*|*@BUCKET@*|*@VERSION@*|*@REGION@*|*@EXPIRES@*) die "ec2-up: the user data has an unfilled @PLACEHOLDER@; not launching" ;; esac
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
        --user-data "$userdata" \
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
check_account
case "$sub" in
    deploy) cmd_deploy "$@" ;;
    outputs) cmd_outputs ;;
    push) cmd_push "$@" ;;
    upload-data) cmd_upload_data "$@" ;;
    run) cmd_run "$@" ;;
    results) cmd_results "$@" ;;
    ec2-up) cmd_ec2_up "$@" ;;
    ec2-status) cmd_ec2_status ;;
    ec2-exec) cmd_ec2_exec "$@" ;;
    ec2-connect) cmd_ec2_connect ;;
    ec2-down) cmd_ec2_down ;;
    *) die "unknown command '$sub'" ;;
esac
