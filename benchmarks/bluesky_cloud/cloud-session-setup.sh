#!/usr/bin/env bash
# Setup script for a Claude Code cloud environment (claude.ai/code) that runs
# the Bluesky benchmark on EC2 with bench-cloud.sh. Paste it into the
# environment's setup script. It installs the AWS CLI v2 (x86_64) and boto3 if
# they are missing. Idempotent; always exits 0, so a hiccup never blocks the
# session (the probe checklist in README.md shows what is missing).
set -u

log() { echo "cloud-session-setup: $*" >&2; }

as_root() {
    if [ "$(id -u)" = 0 ]; then "$@"; elif command -v sudo >/dev/null 2>&1; then sudo -n "$@"; else return 1; fi
}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

install_awscli() {
    local bin_dir install_dir
    curl -fsSL --retry 3 -o "$tmp/awscliv2.zip" https://awscli.amazonaws.com/awscli-exe-linux-x86_64.zip || return 1
    if command -v unzip >/dev/null 2>&1; then
        unzip -q "$tmp/awscliv2.zip" -d "$tmp" || return 1
    else
        # Python's zipfile drops the executable bits; put them back.
        python3 -I -m zipfile -e "$tmp/awscliv2.zip" "$tmp" || return 1
        chmod -R u+x "$tmp/aws" || return 1
    fi
    if as_root "$tmp/aws/install" --update; then
        return 0
    fi
    # No root: install for this user.
    bin_dir=$HOME/.local/bin install_dir=$HOME/.local/aws-cli
    mkdir -p "$bin_dir"
    "$tmp/aws/install" --update -i "$install_dir" -b "$bin_dir" || return 1
    case ":$PATH:" in *":$bin_dir:"*) ;; *) log "add $bin_dir to PATH" ;; esac
}

if command -v aws >/dev/null 2>&1; then
    log "AWS CLI present: $(aws --version 2>&1)"
elif [ "$(uname -m)" != x86_64 ]; then
    log "not x86_64 ($(uname -m)); install the AWS CLI by hand"
elif install_awscli; then
    log "installed $(aws --version 2>&1 || echo 'the AWS CLI')"
else
    log "could not install the AWS CLI"
fi

if python3 -c 'import boto3' >/dev/null 2>&1; then
    log "boto3 present"
elif { command -v uv >/dev/null 2>&1 && uv pip install --quiet --system --break-system-packages boto3; } \
    || python3 -m pip install --quiet --user --break-system-packages boto3 \
    || python3 -m pip install --quiet --user boto3; then
    log "installed boto3"
else
    log "could not install boto3 (only run.py's s3:// paths need it)"
fi

exit 0
