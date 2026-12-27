# Bluesky benchmark in the cloud

The `ursa` binary on the Bluesky follows graph (ICPSR 300499: 2.42B edges, 39.65M
users). This graph is too big to build on a 32 GB laptop, so the run happens on
a large AWS machine:

1. **EC2, for live work.** Start an instance, open a shell, and debug and experiment
   with the same image and data.
2. **Fargate, for repeatable runs.** One `ursa` release, one task, results in S3.
   Started from a laptop (`bench-cloud.sh run`) or from GitHub Actions
   (`.github/workflows/bluesky-bench.yml`).

Both use the same container image, `run.py` inside it, and the same data in S3.
So what works on EC2 runs unchanged on Fargate.

## Files

| File | What it is |
|---|---|
| `run.py` | The benchmark. Every step is its own `ursa` process, with wall/user/sys time, peak memory (footprint, and RSS from `wait4`), notices, and correctness checks. The measuring is the shared runner's, `usecases/_runner/ursa_runner.py`, which `run.py` finds beside itself or in the checkout. Standard library only; `boto3` for `s3://` |
| `smoke_data.py` | Writes a small synthetic stand-in for the two data files, for smoke tests |
| `Dockerfile` | `debian:bookworm-slim`, a released `ursa` installed with the public install script, and `run.py` |
| `stack.yml` | CloudFormation: S3 bucket, ECR, VPC, ECS cluster, Fargate task definition, IAM roles, GitHub OIDC role, the cloud-session operator user, and the instance reaper |
| `bench-cloud.sh` | Deploy, push the image, upload the data, run on Fargate, fetch results, start, command (over SSM) and stop the EC2 instance |
| `ec2-user-data.sh` | The EC2 instance's first boot: its time limit, `bench-finish`, Docker, the image, the data, and `ursa` |
| `dry-run.sh` | What `bench-cloud.sh --dry-run` puts in place of `aws` and `docker` |
| `usecase_cloud.py`, `prices.toml` | The settings, estimate and newest run of a use case, for `bench-cloud.sh --usecase`; the hourly prices it uses |
| `test_usecase_cloud.py` | Tests of the use-case paths, with `--dry-run` and no AWS: `python3 -m unittest benchmarks/bluesky_cloud/test_usecase_cloud.py` |
| `round10/` | One end-to-end run of the standard steps and every feature since round 9, built from a commit on the instance; [how to run it](round10/README.md) |
| `cloud-session-setup.sh` | Setup script for a Claude Code cloud environment: the AWS CLI and boto3 |

## The benchmark (`run.py`)

**Graphs.** With `--before DATE`, only follows before DATE are kept; without it, the whole graph:
- `g`: the follows with the users as a vertex table (every user is a node);
- `ge`: the same follows with no vertex table.

**Steps.** `python3 run.py --list` shows them all.
- build both indexes;
- PageRank, components (weak and strong), triangles and Louvain on each graph;
- `hop` and `shortest_path`;
- GRAPH_TABLE patterns: bound 1- and 2-edge, mutual follows, `ANY SHORTEST`, and the `{1,3}` histogram;
- checks.

`--steps` and `--skip` take step names or groups (`build`, `algorithm`, `traversal`, `pattern`, `check`).

**Checks.** With `--before 2024-01-01`, the graphs are the 95,744,886-edge ones from the round 1–3 reports (`bsky23`, `bsky23e`). Each step's result is compared with the value those reports cross-checked against plain SQL, and a mismatch fails the run (exit status 1). For other cutoffs the values are recorded but not compared.

**Output.** `results.json` (every number, plus notices and errors) and `summary.md` (a table, also used as the GitHub job summary), in `--out`, and in `--results s3://…` when given. Each step has two memory figures: `peak_footprint_bytes` (the **Memory** column), the process's own memory without the memory-mapped index pages, and `peak_rss_bytes` (**Peak RSS**). `meta.memory_measure` in `results.json` says how the footprint was taken on that host.

**Run it anywhere:**

```bash
python3 run.py --data ~/Downloads/ICPSR_300499-V1.1 --work /tmp/bsky --before 2024-01-01

# no dataset: a synthetic stand-in, in seconds
python3 smoke_data.py /tmp/smoke/data
python3 run.py --data /tmp/smoke/data --work /tmp/smoke/work --before 2024-03-01
```

The 2024-01-01 run passes all 23 checked steps on every machine and release so far:

| Where | Release | Total | Index build (`g` / `ge`) | PageRank `g` | Louvain `g` | Peak (largest step) |
|---|---|---|---|---|---|---|
| M-series Mac, 12 cores, 32 GB | 0.9.0 | ~3 min | 27.4 / 25.6 s | 4.1 s | 15.3 s | 6.2 GB (RSS overstates on macOS) |
| M-series Mac | **0.10.0** | 2.4 min | **9.4 / 7.2 s** | 4.4 s | 16.7 s | 4.5 GB (RSS) |
| EC2 r7g.4xlarge, Docker, 250 GB gp3 | 0.9.0 | ~4 min | 40.8 / 39.1 s | 6.6 s | 26.8 s | 6.7 GB |
| Fargate 16 vCPU / 120 GB, arm64, 150 GiB | 0.9.0 | 4.7 min (33 s of it the S3 download) | 35.8 / 34.9 s (55 / 46 s wall) | 15.9 s | 21.5 s | 6.7 GB |

**How to read these numbers:**
- In 0.9.0 the index build ran on one core, so a Graviton3 machine built slower than the laptop. 0.10.0 decodes in parallel.
- Fargate's disk is slower than gp3, so steps that read a lot from disk (the build, PageRank adding the reverse index) take longer there than on EC2.
- Compare runs on the same kind of machine.

Each run's `summary.md` is kept in [`reports/`](reports/), named `<date>-<machine>-<graph>-<release>.md`.

### The full graph

All 2,416,311,437 follows with all 39,650,447 users as nodes (`run.py` without `--before`):

| Item | Value |
|---|---|
| Release | `ursa` 0.10.0, installed natively |
| Machine | EC2 r7g.4xlarge |
| Date | 2026-11-18 |
| Instance time | 70 minutes, about $1.10 |
| Report | [`reports/2026-11-18-ec2-r7g.4xlarge-full-0.10.0.md`](reports/2026-11-18-ec2-r7g.4xlarge-full-0.10.0.md) |

| Step | Wall | Cores busy | Peak RSS |
|---|---|---|---|
| Index build (`describe(g, full => true)`) | 90 s (build 40.8 s) | 2.6 | 44.6 GB |
| Stored index | — | — | 18.6 GiB; 36.9 GiB with the reverse adjacency |
| Index load | 15.3 s | 1.0 | 22.5 GB |
| PageRank (adds the reverse) | 115 s | 8.0 | 42.4 GB |
| Weak / strong components | 63 / 82 s | 1.3 / 1.2 | 22.5 GB |
| Triangles (559.8 billion) | 30.5 min | 15.5 | 65.1 GB |
| Louvain | 27 min | 1.5 | 73.9 GB |
| `hop`, `shortest_path`, MATCH, mutuals, `ANY SHORTEST` | ~16 s each | 1.0 | 22.5 GB |
| `{1,3}` histogram | error: the 10M-path cap (finding N50) | — | — |

**What fits where:**
- **32 GB laptop:** nothing; even loading the index takes 22.5 GB.
- **64 GB:** everything but triangles and Louvain.
- **Fargate's 120 GB task or an r7g.4xlarge:** everything.

At this size the limits are time rather than memory: triangles grow with the hubs, Louvain and the components run near one core, and every query pays the 15 s index load.

**Measurement notes:**
- Peak memory is each `ursa` process's own footprint: on macOS the lifetime peak `phys_footprint` (`proc_pid_rusage`, `RUSAGE_INFO_V4`, read before the process is reaped), on Linux the peak of `RssAnon + RssShmem`, sampled from `/proc/<pid>/status` every 20 ms (so a spike shorter than that can be missed). Neither counts the clean file pages of the memory-mapped stored index, which the kernel can drop and read again (#533).
- Peak RSS (`ru_maxrss` from `wait4`) is kept as a second column. Since #382 a query memory-maps the stored index and the pages it reads count in RSS, so for a step that reads the whole index (PageRank, components) RSS can be several times the footprint. Compare memory across releases by the footprint; the reports before round 5 give RSS (and `phys_footprint` on macOS where noted).
- The first step on each graph builds its index and stores it in the run's database, so later steps load it the way a user's second query does.
- Every run starts with a fresh database.

## AWS

### Sizes and costs

Memory for the full graph is measured (ursa 0.10.0, above). Every step fits Fargate's 120 GB task and an r7g.4xlarge's 128 GiB; the largest is Louvain at 73.9 GB. With ursa 0.9.0 Louvain needed ~155 GB.

**Disk:** ~13 GB of data plus 36.9 GiB of stored index. The task definition asks for 150 GiB of ephemeral storage; the EC2 instance gets a 250 GB gp3 volume.

**Time and cost guards.** The full graph takes about 70 minutes on an r7g.4xlarge, most of it triangles (30 min) and Louvain (27 min).
- **Per-step time limit:** `run.py --timeout SECONDS` (default 3600).
- **Choose the steps:** on the full graph, pass `--steps` with graph `g`'s steps only (the edge-only `ge` builds a second 37 GiB index), and leave out `triangles_g` and `louvain_g` when you don't need them.
- **Start detached:** run long jobs with `ec2-exec --detach NAME …` (or `setsid nohup … &`), so they don't depend on the SSM session (an SSM command is killed at its timeout).
- **Watch, then shut down:** check progress with a short `ec2-exec tail …`, and end the job with `bench-finish`, which uploads the results and terminates the instance. Otherwise run `ec2-down` as soon as the results are in S3.
- **Instance time limit:** every instance terminates itself (`ec2-up --hours`, default 6), and the stack's reaper terminates any that outlive it (see "The runtime limit").

**Cost.** Check these against AWS's pricing pages:

| Item | Cost |
|---|---|
| Fargate, 16 vCPU / 120 GB, ARM, us-east-1 | ~$0.95 per hour |
| EC2 r7g.4xlarge (16 vCPU, 128 GiB) | ~$0.86 per hour on demand; Spot is less |
| S3 (~13 GB) | ~$0.30 per month |

The stack itself costs nothing while idle: no NAT gateway, and S3 traffic goes through a free gateway endpoint.

**Quotas.** New accounts often have 16 On-Demand standard vCPUs (enough for one r7g.4xlarge) and 30 Fargate vCPUs. For an r7g.8xlarge, use Spot (`ec2-up r7g.8xlarge spot`, if the Spot quota allows 32 vCPUs) or ask for an On-Demand quota increase.

### The data's terms

The data comes from ICPSR under its terms of use. Before uploading it to S3, check that keeping it in your own private cloud storage is allowed. The bucket blocks all public access, refuses non-TLS requests, and only the benchmark's roles can read `data/`.

### Setup, once

```bash
cd benchmarks/bluesky_cloud
export AWS_PROFILE=<your profile>     # required; nothing uses the default profile
export BENCH_ACCOUNT=<account id>     # required; every command checks the profile signs in to it

./bench-cloud.sh deploy               # the stack (add CreateGitHubOidcProvider=false if the
                                      # account already has GitHub's OIDC provider)
./bench-cloud.sh upload-data ~/Downloads/ICPSR_300499-V1.1
./bench-cloud.sh push 0.12.0          # needs Docker; builds linux/arm64 (Fargate and the workflow)
```

`push` needs Docker, and Docker needs to reach `deb.debian.org` to build. EC2 runs don't need the image at all (see "Native runs on EC2").

### Live work on EC2

```bash
./bench-cloud.sh ec2-up                      # r7g.4xlarge; or: ec2-up r7g.8xlarge spot --hours 3
./bench-cloud.sh ec2-connect                 # a shell over SSM; no SSH key, no open port
#   on the instance: data in /work/data, `ursa` on the PATH, the image pulled, see /etc/motd
./bench-cloud.sh ec2-exec 'free -g; ls /work/data'   # or one command, no shell (SSM Run Command)
./bench-cloud.sh ec2-status                  # state, launch time, expiry, SSM agent
./bench-cloud.sh ec2-down                    # terminate it: it costs money every hour
```

Connecting needs the Session Manager plugin for the AWS CLI; `ec2-exec` and `ec2-status` don't. The instance has no inbound ports, and its role can only read the data, write results and pull the image.

### Native runs on EC2

This is how the full graph ran. The instance's first boot installs the released `ursa` (`URSA_VERSION`) and copies everything under the bucket's `data/` to `/work/data`, so put the scripts there too:

```bash
BUCKET=$(./bench-cloud.sh outputs | awk '/ Bucket /{print $4}')
aws s3 cp run.py s3://$BUCKET/data/tools/run.py       # first: the instance copies data/ when it boots
aws s3 cp ../../usecases/_runner/ursa_runner.py s3://$BUCKET/data/tools/ursa_runner.py   # run.py imports it
URSA_VERSION=0.12.0 ./bench-cloud.sh ec2-up
./bench-cloud.sh ec2-exec 'cloud-init status --wait'  # first boot done: data copied, ursa installed
# Detached, so it outlives the SSM command. The steps are the full-graph run's: graph g
# only, since the edge-only ge would build a second 37 GiB index. bench-finish uploads
# out/ and the job's log to results/<run id>/, then shuts the instance down (terminating it).
./bench-cloud.sh ec2-exec --detach full '
python3.11 /work/data/tools/run.py --data /work/data --work /work/full \
    --steps build_g,load_g,pagerank_g,wcc_g,scc_g,triangles_g,louvain_g,hop_1,hop_2,shortest_path,match_1edge_g,match_2edge_g,mutuals,any_shortest
bench-finish $(date -u +%Y%m%dT%H%M%SZ)-ec2-full-ursa-0.12.0 /work/full/out'
./bench-cloud.sh ec2-exec tail -n 20 /work/jobs/full.log   # progress
./bench-cloud.sh results                                   # when the instance is gone
```

`run.py` needs Python 3.10 or later, and Amazon Linux 2023's default `python3` is 3.9, so the first boot installs `python3.11`. If `bench-finish` cannot upload, it leaves the instance up (until its time limit) so the results can still be copied. For the cross-library comparison, `../compare/ec2-run.sh` does all of this in one script.

### A Fargate run

```bash
URSA_VERSION=0.12.0 ./bench-cloud.sh run --before 2024-01-01     # the checked 95.7M-edge graph
URSA_VERSION=0.12.0 ./bench-cloud.sh run --steps build_g,load_g,pagerank_g,wcc_g,scc_g,louvain_g   # the whole graph
./bench-cloud.sh results                                          # the newest run's results
```

`run` registers a task definition revision for that version's image, starts the task, waits for it, and downloads the results to `results/<run id>/`. Ctrl-C stops the task.

### GitHub Actions

`.github/workflows/bluesky-bench.yml` runs the same thing by hand (Actions → Bluesky benchmark → Run workflow). Its inputs are the version, the cutoff, and the steps. To set it up:

1. Deploy the stack (above). Its `GitHubRoleArn` output is a role only jobs in the `bluesky-bench` environment of `cldixon/ursa` can assume, through OIDC. No AWS keys are stored in GitHub.
2. In the repository settings, create the environment `bluesky-bench`. Add yourself as a required reviewer, so every run (and its cost) waits for approval.
3. On that environment, set the variables:
   - `BENCH_ACCOUNT`: the account id;
   - `BENCH_ROLE_ARN`: the `GitHubRoleArn` output;
   - optionally `BENCH_AWS_REGION` and `BENCH_STACK`.

The runner (`ubuntu-24.04-arm`, free for public repositories) builds and pushes the image, runs `bench-cloud.sh run`, and waits. The task does the work. The summary goes to the job page and the results to an artifact. Cancelling the workflow stops the task.

### Running from a Claude Code cloud session

A Claude Code cloud session (claude.ai/code) can run the EC2 benchmark instead of a laptop. It reaches AWS only through its APIs: `ec2-up`, `ec2-exec` and `ec2-status` (SSM Run Command, no SSH and no interactive session), `ec2-down`, `results`, and S3. Fargate (`run`, `push`) stays on the laptop and GitHub Actions paths.

The session's VM pauses when idle and can be reclaimed, which kills its background commands. So nothing on the session side has to stay alive: the run is detached on the instance, ends with `bench-finish` (results to S3, then the instance terminates), and the instance has a time limit whatever happens (see "The runtime limit").

**One-time steps (the maintainer):**

1. Deploy the stack from a laptop (`./bench-cloud.sh deploy`). It creates the operator policy (output `OperatorPolicyArn`) and an IAM user with only that policy (output `OperatorUserName`), with no access key and no console password. `CreateOperatorUser=false` skips the user.
2. In the IAM console, open that user → Security credentials → Create access key ("Application running outside AWS"). Copy the two values straight into step 3; don't keep them anywhere else.
3. In claude.ai/code, create a **personal** cloud environment (not one shared with others):
   - Network access: **Limited**, with **Allow package managers** (it allows `*.amazonaws.com`, through the session's proxy).
   - Environment variables:
     ```
     AWS_ACCESS_KEY_ID=<from step 2>
     AWS_SECRET_ACCESS_KEY=<from step 2>
     AWS_REGION=us-east-1
     BENCH_ACCOUNT=<the account id>
     AWS_PAGER=
     ```
   - Setup script: the contents of [`cloud-session-setup.sh`](cloud-session-setup.sh). It installs the AWS CLI v2 and boto3 if they're missing.

**About the key.** A cloud environment's variables are readable by anyone with access to the environment and by everything that runs in its sessions. That is why the environment is personal and the user can only do what the operator policy allows (below), which still includes reading the dataset in `data/`, so its terms apply. Rotate the key regularly (create a second key, update the environment, then deactivate and delete the old one), deactivate it at once if it may have leaked, and delete it when the cloud path is no longer used. The IAM console shows when it was last used.

**Probe checklist**, in the first session:

```bash
cd benchmarks/bluesky_cloud
aws --version && aws sts get-caller-identity       # the operator user, in BENCH_ACCOUNT
./bench-cloud.sh outputs
./bench-cloud.sh ec2-up t4g.small --hours 1        # a small instance with a 1-hour limit
./bench-cloud.sh ec2-status                        # running, with its expiry; SSM agent Online
./bench-cloud.sh ec2-exec 'echo hello from $(hostname); cloud-init status'
./bench-cloud.sh ec2-down
BUCKET=$(./bench-cloud.sh outputs | awk '/ Bucket /{print $4}')
date > probe.txt && aws s3 cp probe.txt "s3://$BUCKET/data/tools/probe.txt" \
    && aws s3 cp "s3://$BUCKET/data/tools/probe.txt" - && rm probe.txt
gh api repos/cldixon/ursa/pulls --jq '.[].title'   # REST works; `gh pr` and `gh issue` don't
```

The operator cannot delete objects, so the probe file stays (one line, in `data/tools/`). In a cloud session, `gh pr …` and `gh issue …` fail because GraphQL is blocked; use `gh api` (REST) instead, for example `gh api repos/cldixon/ursa/pulls -f title=… -f head=… -f base=main -f body=…` to open a pull request.

**A full run** is the one in "Native runs on EC2": copy `run.py` to `data/tools/`, `ec2-up --hours 3`, wait for `cloud-init status --wait`, start the run with `ec2-exec --detach … bench-finish …`, and check back later with `ec2-status`, `ec2-exec tail …` and `results`. `ec2-exec` waits up to `--timeout` seconds (default 600), and SSM returns at most 24,000 characters of output, so long or chatty commands belong in `--detach`. Commands run as root with `HOME=/root` and a standard `PATH` (SSM itself sets neither, which breaks tools such as `rustup` and `cargo`), and a detached job inherits them.

**What the operator policy allows** (`OperatorPolicy` in `stack.yml`):
- read the stack's outputs, and the public Amazon Linux AMI parameters;
- launch instances only of the `OperatorInstanceTypes` (default `r7g.*`, `t4g.*`), from Amazon-owned images, with the stack's instance profile, subnets and security group, IMDSv2, no key pair, a root volume of at most 500 GB, and the `ursa-bench` and `ursa-bench-expires` tags at launch (tags can be set only by the launch itself);
- run `AWS-RunShellScript` on, and terminate, only instances tagged `ursa-bench=<stack>`;
- pass only the instance role, only to EC2;
- read `data/` and `results/`, write `data/tools/` and `results/`, list the bucket.

No IAM or CloudFormation writes, no ECS or ECR, no deletes in S3.

### The runtime limit

Every benchmark instance ends on its own, in two layers:

1. **On the instance.** `ec2-up --hours H` (or `BENCH_MAX_HOURS`; default 6) tags the instance `ursa-bench-expires=<UTC time>` at launch, and the first thing its user data does, before anything that can fail, is schedule `shutdown -h` for that time. The instance was launched with shutdown behavior `terminate`, so it is terminated, volume and all. `ec2-up` refuses an `H` above the reaper's hard maximum.
2. **The reaper.** A small Lambda in the stack (`Reaper`), run every 15 minutes, terminates this stack's `ursa-bench` instances that are past their `ursa-bench-expires` tag, or older than `HardMaxHours` (a stack parameter, default 12) whatever the tag says, including instances with no tag. Its log group says what it kept and terminated. It covers instances started from a laptop too. About 2,900 short runs a month, well inside Lambda's free tier.

The operator cannot change the expiry tag after launch: it may create tags only as part of `RunInstances`, and cannot delete them. A root shell on the instance can cancel the scheduled shutdown (`shutdown -c`), but not the reaper. A run that needs longer must be launched with more hours, up to `HardMaxHours`.

### Tear down

```bash
aws cloudformation delete-stack --stack-name ursa-bluesky-bench
```

The bucket is kept (it has `DeletionPolicy: Retain`) so results and data survive. Empty and delete it by hand if you want it gone. Delete the ECR images first, or the repository's deletion fails.

## Any use case on this stack

The same stack runs any `usecases/<slug>/`, with an image of its own (`benchmarks/compare/Dockerfile`: a released `ursa`, every use case, the shared runner and the comparison engines). **This path has been followed with `--dry-run` only: nothing has run on AWS yet.**

```bash
export URSA_VERSION=0.16.0            # a released version; use cases have no default
./bench-cloud.sh estimate --usecase karate --size sample          # reads files only
./bench-cloud.sh run --usecase karate --size sample --dry-run     # every command it would run
./bench-cloud.sh push --usecases                                  # build and push the image
./bench-cloud.sh run --usecase karate --size sample --compare     # Fargate; costs money
./bench-cloud.sh fetch-results --usecase karate                   # the newest karate run
```

- **The estimate** is printed first by `run` and `ec2-up` too. Its time comes from the newest committed report of that use case at that size. If there is none it says so, and shows only the hourly price and what the time limit allows. Prices are in `prices.toml`; a type that is not there gets no cost.
- **Settings.** `usecase.toml` gives each size an `instance` (the EC2 type) and `max_hours`. `ec2-up` takes another TYPE as an argument, and `--hours` changes the limit. Fargate always uses the stack's task size.
- **Data.** The sample is in the image. For `mid` and `full`, run `fetch.py` and `prep.py` locally, then `upload-data --usecase SLUG --size SIZE DIR`, which copies DIR to `s3://<bucket>/usecases/<slug>/<size>/`. Tasks and instances can read that prefix only once the stack has been deployed with this version of `stack.yml`. The sample does not need that.
- **Results** go to `results/<slug>/<run id>/` in the bucket, the comparison's under `compare/`.
- **Time limits.** On EC2 they are the ones in "The runtime limit" above. The reaper does not see Fargate tasks, so there the container enforces the limit itself (`usecases/_runner/cloud.py --max-hours`): it stops the run, uploads what was written, and exits with status 124.
- **On an instance**, `ec2-up --usecase` copies the size's data and pulls the image; `/etc/motd` has the `docker run` command. End with `bench-finish <slug>/<run id> /work/run/out`.
- **The image has the use cases as they were when it was pushed.** Push again after changing one.
- **The release must have the functions a use case calls.** On the sample, 0.16.0 passes `karate` and `airlines`; `ad-chains`, `aml`, `co-purchase`, `common-crawl`, `crates`, `ldbc-snb` and `ownership` fail on it (checked 2026-12-24).
- **GitHub Actions:** `.github/workflows/usecase-bench.yml`, started by hand. It uses the `bluesky-bench` environment, because the stack's role trusts only that one. Its first job prints the estimate, so a required reviewer can read it before approving the run.
