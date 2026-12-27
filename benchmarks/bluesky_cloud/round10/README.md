# Round 10: one end-to-end run on EC2

What rounds 1 to 9 timed, again, and every feature added since, on `bsky23` (95.7M follows) and the full graph (2.4 billion). `reports/2026-12-25-ec2-r7g.4xlarge-bsky23-full-round10.md` is the report of its first run.

| File | What it is |
|---|---|
| `round10.sh` | Runs on the instance: installs Rust 1.97.0, builds `ursa` at a commit, runs the steps, uploads the results, and with `FINISH=1` ends the instance |
| `steps10.py` | Every step's SQL, timeout and guards. `run.py`'s own steps are imported from it, not copied |
| `measure10.py` | Runs each step in its own `ursa` process under `/usr/bin/time -v`; one line of `results.jsonl` a run |
| `report10.py`, `baseline.json` | The results as Markdown tables, beside rounds 8 and 9's figures |

```bash
cd benchmarks/bluesky_cloud                      # ec2-up must run from the repository
COMMIT=$(git rev-parse origin/main)
RUN=round10-${COMMIT:0:9}
BUCKET=$(./bench-cloud.sh outputs | awk '/ Bucket /{print $4}')

round10/round10.sh --dry-run "$COMMIT"           # every step and its SQL; runs nothing
tar -czf /tmp/round10.tgz -C . round10
aws s3 cp /tmp/round10.tgz "s3://$BUCKET/data/tools/round10.tgz"
URSA_VERSION=0.17.0 ./bench-cloud.sh ec2-up r7g.4xlarge --hours 8   # costs money from here
./bench-cloud.sh ec2-exec --timeout 1800 'cloud-init status --wait; ls -l /work/data; tar -xzf /work/data/tools/round10.tgz -C /work'
./bench-cloud.sh ec2-exec --detach round10 "FINISH=1 /work/round10/round10.sh $COMMIT"

./bench-cloud.sh ec2-exec 'tail -n 5 /work/jobs/round10.log; cat /work/r10/out/running; df -h /work; free -g'
./bench-cloud.sh results "$RUN"                  # any time: it uploads every 5 minutes
python3 round10/report10.py "results/$RUN" --fill reports/NEW-REPORT.md   # a copy of the round 10 report, which keeps its fill markers
./bench-cloud.sh ec2-status                      # nothing should be left
./bench-cloud.sh ec2-down                        # if anything is
```

- **After any stop,** start it again with the same command. Steps with a result are not run again. Add `--retry` for those that failed or timed out, `--only 'string.*'` for some of them.
- **Time.** Each step has a timeout, and none runs past 15 minutes before the instance's own end. What did not run is recorded as skipped.
- **If the build or the driver fails,** the instance stays up, to look at, until its time limit. Run `ec2-down` if you do not need it.
- **Locally,** `measure10.py` runs on any pair of files in the ICPSR format, for example from `../smoke_data.py`. Every check then fails, as the known answers are the real graph's.
