# Running benchmarks on the home cluster

Benchmarks run as Kubernetes Jobs in the `hello-computer` namespace, applied
by Flux from `dbirks/home-k8s`. `scripts/cluster-bench.sh` only reads the
cluster with `kubectl --context admin@home`.

## One run, end to end

```sh
# 1. Use an image CI pushes to GHCR on relevant pushes to main:
IMAGE=ghcr.io/dbirks/hello-computer-sandbox:sha-abc1234

# 2. Render the manifest to check it before submitting.
scripts/cluster-bench.sh render my-bench "$IMAGE" 2 -- --suite regression

# 3. Write it into the GitOps clone, review, then publish.
scripts/cluster-bench.sh submit my-bench "$IMAGE" 2 -- --suite regression
scripts/cluster-bench.sh submit my-bench "$IMAGE" 2 -- --suite regression --push

# 4. Wait for it (a failed shard reports instead of hanging).
scripts/cluster-bench.sh wait my-bench

# 5. Unpack each shard's results into runs/cluster/my-bench/shard-N/.
scripts/cluster-bench.sh fetch my-bench

# 6. Remove the job file from the repo (Flux would otherwise rerun it).
scripts/cluster-bench.sh clean my-bench --push
```

## Notes

- Shards get `SHARD_INDEX`/`SHARD_COUNT`; `bench` splits the suite with them. Results land in `/runs`.
- Each shard prints a gzip tar (scorecards, summaries, traces, annotated
  frames of failed runs) capped at 5 MiB, so kubelet log rotation keeps it;
  when frames don't fit it keeps the last 6 per failed run, then drops them.
  `fetch` decodes it from `kubectl logs`, so no volume is needed.
- Jobs avoid the node that serves the models and keep all shards on one node,
  so candidate and baseline compare fairly on the same hardware.
- `submit`/`clean` refuse while the clone has changes outside `apps/hello-computer/`; `HOME_K8S_DIR` picks another clone.
