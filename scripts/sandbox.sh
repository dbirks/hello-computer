#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
COMPOSE=(docker compose -f "$ROOT/sandbox/docker-compose.yml")

usage() {
  echo "usage: $0 build|up|down|do <cmd...>|run <cmd...>|shot <file.png>" >&2
  exit 2
}

# The model settings of this shell, passed by name so no value is printed.
model_settings() {
  local name
  while IFS= read -r name; do
    case "$name" in
      PLANNER_*|VALEN_*|VOICE_*|DECIDER_KIND) printf -- '-e\n%s\n' "$name" ;;
    esac
  done < <(compgen -e)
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
  do)
    # Runs a command in the desktop that `up` started, the one noVNC shows.
    [[ $# -gt 0 ]] || usage
    mapfile -t settings < <(model_settings)
    "${COMPOSE[@]}" exec "${settings[@]}" desktop "$@"
    ;;
  run)
    # Runs a command in a fresh desktop of its own, then removes it.
    [[ $# -gt 0 ]] || usage
    mkdir -p "$ROOT/runs"
    mapfile -t settings < <(model_settings)
    "${COMPOSE[@]}" run --rm -v "$ROOT/runs:/runs" -e RUNS_DIR=/runs \
      "${settings[@]}" desktop "$@"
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
