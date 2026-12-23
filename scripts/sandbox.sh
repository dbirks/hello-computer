#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
COMPOSE=(docker compose -f "$ROOT/sandbox/docker-compose.yml")

usage() {
  echo "usage: $0 build|up|down|run <cmd...>|shot <file.png>" >&2
  exit 2
}

[[ $# -gt 0 ]] || usage
action=$1
shift

case "$action" in
  build)
    [[ $# -eq 0 ]] || usage
    "${COMPOSE[@]}" build desktop
    ;;
  up)
    [[ $# -eq 0 ]] || usage
    "${COMPOSE[@]}" up -d
    ready=0
    for _ in {1..150}; do
      if curl -fsS --max-time 1 http://127.0.0.1:8081/__health >/dev/null 2>&1 \
        && curl -fsS --max-time 1 http://127.0.0.1:6080/vnc.html >/dev/null 2>&1; then
        ready=1
        break
      fi
      sleep 0.1
    done
    if [[ "$ready" -ne 1 ]]; then
      echo "sandbox did not become ready; check the container logs" >&2
      exit 1
    fi
    ;;
  down)
    [[ $# -eq 0 ]] || usage
    "${COMPOSE[@]}" down
    ;;
  run)
    [[ $# -gt 0 ]] || usage
    mkdir -p "$ROOT/runs"
    run_args=(run --rm -v "$ROOT/runs:/runs" -e RUNS_DIR=/runs)
    while IFS= read -r name; do
      case "$name" in
        PLANNER_*|VALEN_*|VOICE_*|DECIDER_KIND)
          run_args+=(-e "$name")
          ;;
      esac
    done < <(compgen -e)
    "${COMPOSE[@]}" "${run_args[@]}" desktop "$@"
    ;;
  shot)
    [[ $# -eq 1 ]] || usage
    mkdir -p "$(dirname -- "$1")"
    "${COMPOSE[@]}" exec -T desktop node /opt/hello/screenshot.mjs >"$1"
    ;;
  *)
    usage
    ;;
esac
