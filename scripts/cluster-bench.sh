#!/usr/bin/env bash
# Run benchmarks on the home cluster as GitOps Jobs.
#
# Changes go through the dbirks/home-k8s clone (Flux applies what lands on
# its main); kubectl is only used for reading: get, logs, wait. Never apply,
# delete or exec against the cluster from here.
#
# Usage:
#   cluster-bench.sh render NAME IMAGE SHARDS -- <bench args...>
#   cluster-bench.sh submit [--push] NAME IMAGE SHARDS -- <bench args...>
#   cluster-bench.sh wait NAME
#   cluster-bench.sh fetch NAME [DIR]
#   cluster-bench.sh clean NAME [--push]
#
# submit/clean write job-NAME.yaml under apps/hello-computer/ in the clone
# and refuse while anything outside that directory is changed. They commit
# and push only with --push. fetch unpacks each shard's result bundle (the
# base64 blob the Job prints to stdout) into DIR/shard-N/.
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
TMPL="$ROOT/cluster/job.yaml.tmpl"
GITOPS=${HOME_K8S_DIR:-$HOME/.cache/hello-computer/home-k8s}
APPS=apps/hello-computer
KCTX=admin@home
NS=hello-computer
# 4.5 h in seconds: covers the Job's 4 h active deadline plus scheduling.
WAIT_SECS=${WAIT_SECS:-16200}

die() {
    echo "cluster-bench: $*" >&2
    exit 1
}

usage() {
    sed -n '2,18p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2
    exit 2
}

# kubectl reads only: get, logs, wait.
kread() {
    kubectl --context "$KCTX" -n "$NS" "$@"
}

# Rejects names that are not valid Kubernetes resource names.
check_name() {
    [[ $1 =~ ^[a-z0-9]([-a-z0-9]*[a-z0-9])?$ ]] ||
        die "'$1' is not a valid job name (lowercase letters, digits, '-')"
}

check_shards() {
    [[ $1 =~ ^[1-9][0-9]*$ ]] || die "SHARDS must be a positive integer, got '$1'"
}

render_manifest() { # name image shards [bench args...]
    local name=$1 image=$2 shards=$3
    shift 3
    local quoted="" arg
    for arg in "$@"; do
        # %q keeps args with spaces or quotes valid inside the pod's bash -c.
        quoted+="$(printf '%q ' "$arg")"
    done
    [[ -f $TMPL ]] || die "missing template $TMPL"
    local manifest
    manifest=$(<"$TMPL")
    manifest=${manifest//__NAME__/$name}
    manifest=${manifest//__IMAGE__/$image}
    manifest=${manifest//__SHARDS__/$shards}
    manifest=${manifest//__ARGS__/$quoted}
    printf '%s\n' "$manifest"
}

# Splits positional args at the first "--": PRE holds name/image/shards,
# POST holds the bench args.
PRE=()
POST=()
split_args() {
    PRE=()
    POST=()
    local seen=0 arg
    for arg in "$@"; do
        if [[ $seen -eq 0 && $arg == -- ]]; then
            seen=1
            continue
        fi
        if [[ $seen -eq 0 ]]; then PRE+=("$arg"); else POST+=("$arg"); fi
    done
}

gitops_ready() {
    [[ -d $GITOPS/.git ]] || die "no GitOps clone at $GITOPS (set HOME_K8S_DIR)"
}

# Refuses to touch the clone while anything outside apps/hello-computer/ is
# changed, so we never sweep someone else's work into a commit.
check_clone_clean() {
    local outside
    outside=$(git -C "$GITOPS" status --porcelain | grep -v "^.. $APPS/" || true)
    if [[ -n $outside ]]; then
        echo "cluster-bench: refusing, the clone has changes outside $APPS/:" >&2
        printf '%s\n' "$outside" >&2
        exit 1
    fi
}

cmd_render() {
    split_args "$@"
    [[ ${#PRE[@]} -eq 3 ]] || usage
    check_name "${PRE[0]}"
    check_shards "${PRE[2]}"
    render_manifest "${PRE[0]}" "${PRE[1]}" "${PRE[2]}" "${POST[@]}"
}

cmd_submit() { # uses the global PUSH; --push was stripped by main
    split_args "$@"
    [[ ${#PRE[@]} -eq 3 ]] || usage
    local name=${PRE[0]} image=${PRE[1]} shards=${PRE[2]}
    check_name "$name"
    check_shards "$shards"
    gitops_ready
    git -C "$GITOPS" pull --rebase --quiet
    local file=$APPS/job-"$name".yaml
    render_manifest "$name" "$image" "$shards" "${POST[@]}" >"$GITOPS/$file"
    check_clone_clean
    git -C "$GITOPS" diff --stat -- "$file" || true
    # A brand-new job file is untracked, so git diff stays silent; show its
    # stats anyway without touching the index.
    if git -C "$GITOPS" ls-files --error-unmatch "$file" >/dev/null 2>&1; then
        :
    else
        git diff --no-index --stat /dev/null "$GITOPS/$file" || true
    fi
    git -C "$GITOPS" status --porcelain -- "$file"
    if [[ ${PUSH:-0} -eq 1 ]]; then
        git -C "$GITOPS" add -- "$file"
        git -C "$GITOPS" commit -m "hello-computer: benchmark job $name" --quiet
        git -C "$GITOPS" push --quiet
        echo "cluster-bench: pushed $file; Flux will apply it"
    else
        echo "cluster-bench: wrote $GITOPS/$file (add --push to commit and push)"
    fi
}

cmd_wait() {
    split_args "$@"
    [[ ${#PRE[@]} -eq 1 ]] || usage
    local name=${PRE[0]}
    check_name "$name"
    # Watch for Complete or Failed: waiting only for Complete would hang
    # for the whole timeout when a shard fails (backoffLimit is 0, so the
    # job goes straight to Failed).
    local deadline=$((SECONDS + WAIT_SECS)) state pod
    while true; do
        state=$(kread get "job/$name" \
            -o 'jsonpath={range .status.conditions[*]}{.type}{"\n"}{end}' 2>/dev/null || true)
        if printf '%s\n' "$state" | grep -qx Complete; then
            echo "cluster-bench: job $name completed"
            return 0
        fi
        if printf '%s\n' "$state" | grep -qx Failed; then
            echo "cluster-bench: job $name failed; shards in state Failed:" >&2
            local pods
            pods=$(kread get pods -l "batch.kubernetes.io/job-name=$name" \
                --field-selector=status.phase=Failed -o name || true)
            if [[ -z $pods ]]; then
                echo "cluster-bench: no Failed pods found for $name" >&2
            fi
            while IFS= read -r pod; do
                [[ -n $pod ]] || continue
                echo "--- $pod (last 20 log lines) ---" >&2
                kread logs "$pod" --tail=20 >&2 || echo "cluster-bench: could not read logs of $pod" >&2
            done <<<"$pods"
            return 1
        fi
        if ((SECONDS >= deadline)); then
            echo "cluster-bench: job $name did not finish in $((WAIT_SECS / 60))m" >&2
            kread get "job/$name" -o wide || true
            return 1
        fi
        sleep 15
    done
}

cmd_fetch() {
    split_args "$@"
    [[ ${#PRE[@]} -ge 1 && ${#PRE[@]} -le 2 ]] || usage
    local name=${PRE[0]}
    check_name "$name"
    local dir=${PRE[1]:-$ROOT/runs/cluster/$name}
    local shards
    shards=$(kread get "job/$name" -o jsonpath='{.spec.completions}') ||
        die "could not read job $name (is it on the cluster?)"
    [[ $shards =~ ^[0-9]+$ ]] || die "job $name reports completions='$shards'"
    local i logs bundle failed=0
    for ((i = 0; i < shards; i++)); do
        # Indexed Job pods are named <job>-<index>-<random>, so select by
        # the labels the Job controller sets instead of guessing names.
        # --tail=-1: kubectl logs defaults to the last 10 lines, which
        # would cut the bundle off at its BEGIN marker.
        logs=$(kread logs --tail=-1 \
            -l "batch.kubernetes.io/job-name=$name,batch.kubernetes.io/job-completion-index=$i") || {
            echo "cluster-bench: shard $i: could not read its pod logs" >&2
            failed=1
            continue
        }
        bundle=$(printf '%s\n' "$logs" |
            awk '/^-----BEGIN HELLO RESULT-----$/{flag=1; next} /^-----END HELLO RESULT-----$/{flag=0} flag')
        if [[ -z $bundle ]]; then
            echo "cluster-bench: shard $i: no BEGIN/END result markers in its logs (did the pod crash before packing?)" >&2
            failed=1
            continue
        fi
        mkdir -p "$dir/shard-$i"
        if ! printf '%s\n' "$bundle" | base64 -d | tar -xzf - -C "$dir/shard-$i"; then
            echo "cluster-bench: shard $i: the decoded bundle is not a readable tar.gz (log rotation may have cut it)" >&2
            failed=1
            continue
        fi
        echo "cluster-bench: shard $i unpacked into $dir/shard-$i"
    done
    return "$failed"
}

cmd_clean() {
    split_args "$@"
    [[ ${#PRE[@]} -eq 1 ]] || usage
    local name=${PRE[0]}
    check_name "$name"
    gitops_ready
    local file=$APPS/job-"$name".yaml
    local state
    state=$(git -C "$GITOPS" status --porcelain -- "$file")
    if [[ ! -f $GITOPS/$file && -z $state ]]; then
        die "no such job file: $GITOPS/$file"
    fi
    if [[ -f $GITOPS/$file ]]; then
        if git -C "$GITOPS" ls-files --error-unmatch -- "$file" >/dev/null 2>&1; then
            # Tracked job: only pull while we still hold it; a previous
            # "clean" without --push may have staged the deletion, which
            # would block a rebase.
            git -C "$GITOPS" pull --rebase --quiet
            git -C "$GITOPS" rm --quiet -- "$file"
        else
            # Submitted but never pushed: untracked, so just remove it.
            rm -- "$GITOPS/$file"
        fi
    fi
    check_clone_clean
    if git -C "$GITOPS" diff --cached --quiet; then
        # The file was untracked, so removing it staged nothing to commit.
        echo "cluster-bench: removed $file (it was never committed; nothing to push)"
        return 0
    fi
    git -C "$GITOPS" diff --cached --stat
    if [[ ${PUSH:-0} -eq 1 ]]; then
        git -C "$GITOPS" commit -m "hello-computer: remove benchmark job $name" --quiet
        git -C "$GITOPS" push --quiet
        echo "cluster-bench: pushed the removal of $file"
    else
        echo "cluster-bench: staged the removal of $file (add --push to publish)"
    fi
}

main() {
    [[ $# -ge 1 ]] || usage
    local cmd=$1
    shift
    local PUSH=0 args=() arg
    for arg in "$@"; do
        if [[ $arg == --push ]]; then PUSH=1; else args+=("$arg"); fi
    done
    case $cmd in
        render) cmd_render "${args[@]}" ;;
        submit) cmd_submit "${args[@]}" ;;
        wait) cmd_wait "${args[@]}" ;;
        fetch) cmd_fetch "${args[@]}" ;;
        clean) cmd_clean "${args[@]}" ;;
        *) usage ;;
    esac
}

main "$@"
