# shellcheck shell=bash
# Sourced by bench-cloud.sh --dry-run. Replaces `aws` and `docker` with
# functions that print the command and answer with made-up values, so every path
# can be followed with no AWS CLI, no credentials and no way to change anything.

exec 3>&2  # some callers discard stderr; the log goes here

dry_log() { # print one command, its long arguments (user data, JSON files) below it
    local arg prev='' long=()
    printf 'dry-run:' >&3
    for arg in "$@"; do
        if [ "$prev" = --user-data ]; then
            printf ' <below>' >&3; long+=("$arg")
        else
            printf ' %q' "$arg" >&3
            case "$arg" in file://*) long+=("$(cat "${arg#file://}")") ;; esac
        fi
        prev=$arg
    done
    echo >&3
    for arg in ${long[@]+"${long[@]}"}; do printf '%s\n' "$arg" | sed 's/^/    | /' >&3; done
}

docker() {
    dry_log docker "$@"
    [ "$1" != login ] || cat >/dev/null
}

aws() {
    local name
    dry_log aws "$@"
    case "$1 $2" in
        'sts get-caller-identity') echo "$BENCH_ACCOUNT" ;;
        'cloudformation describe-stacks')
            name=$(printf '%s\n' "$*" | sed -n "s/.*OutputKey=='\([A-Za-z]*\)'.*/\1/p")
            case "$name" in
                '') echo '(the stack outputs)' ;;
                ReaperHardMaxHours) echo 12 ;;  # stack.yml's default for HardMaxHours
                RepositoryUri) echo "$BENCH_ACCOUNT.dkr.ecr.$AWS_REGION.amazonaws.com/$STACK" ;;
                Subnets) echo subnet-dryrun1,subnet-dryrun2 ;;
                *) echo "dry-run-$name" | tr '[:upper:]' '[:lower:]' ;;
            esac ;;
        'ecr get-login-password') echo dry-run ;;
        'ecs describe-task-definition')
            echo '{"family": "dry-run", "containerDefinitions": [{"name": "bench", "image": "dry-run"}]}' ;;
        'ecs register-task-definition') echo arn:dry-run:task-definition ;;
        'ecs run-task') echo arn:dry-run:task ;;
        'ecs describe-tasks')
            case "$*" in *lastStatus*) echo STOPPED ;; *) printf '0\tdry run\n' ;; esac ;;
        's3api list-objects-v2')
            case "$*" in
                *'--output json'*)
                    echo "{\"Contents\": [{\"Key\": \"results/$USECASE/dry-run-${SIZE:-sample}-run/summary.md\", \"LastModified\": \"2026-01-01T00:00:00Z\"}]}" ;;
                *) echo results/dry-run/ ;;
            esac ;;
        # No instance for ec2-up, which refuses a second one; one for the rest.
        'ec2 describe-instances') [ "${sub:-}" = ec2-up ] || echo i-dryrun ;;
        'ec2 run-instances') echo i-dryrun ;;
        'ssm get-parameter') echo ami-dryrun ;;
        'ssm describe-instance-information') echo Online ;;
        'ssm send-command') echo dry-run-command ;;
        'ssm get-command-invocation')
            case "$*" in
                *'--output json'*) echo '{"ResponseCode": 0, "Status": "Success", "CommandId": "dry-run-command"}' ;;
                *) echo Success ;;
            esac ;;
    esac
}
