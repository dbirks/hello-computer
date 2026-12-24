#!/usr/bin/env bash
# Voice end to end: a spoken request runs a real task, inside the sandbox.
#
# For every story in evals/voice/stories.json this script
#
# 1. starts the hello-bench sandbox container (Xvfb, Openbox, Chromium on the
#    mock mail site, the mock control server),
# 2. runs `agent serve` with voice enabled inside it, fed from the fixture
#    clips instead of a microphone: the pw-record shim in scripts/voice_e2e/
#    is mounted over the recorder command the service starts (see
#    crates/mcp-cli/src/cli/serve/voice.rs), so no product code changed,
# 3. records every service message the hub sends, with timestamps,
# 4. touches the feed trigger once the story's next clip is due (stories b
#    and c: once the run is far enough along; story d: when it ended),
# 5. evaluates the story's checks against the mock site's state afterwards,
#    the way bench does, and reports the timings.
#
# Nothing touches the host desktop, sound or microphone; everything happens
# in the container. The live voice server is shared: sessions run one at a
# time and the script waits at least 22 s (default 25) between them. Secrets
# reach docker run by name (-e VAR), never by value, and are never printed.
#
# Usage:
#   scripts/voice_e2e.sh [--stories a,b,c,d] [--repeats N] [--control-port P]
#
# Environment:
#   scripts/env.sh supplies PLANNER_BASE_URL and PLANNER_API_KEY; the voice
#   address is built from them exactly like ~/.cache/hello-computer/voicelive.sh.
#   VOICE_E2E_IMAGE picks the image (default hello-sandbox:dev).
#   VOICE_E2E_AGENT points at an agent binary to run instead of the image's:
#   it is mounted over /opt/hello/bin/agent, so an unreleased build (a
#   static musl binary works) is what the stories run against.
#   VOICE_E2E_GAP sets the seconds between live voice sessions (default 25).
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
IMAGE="${VOICE_E2E_IMAGE:-hello-sandbox:dev}"
FIXTURES="$ROOT/evals/audio_fixtures"
STORIES_JSON="$ROOT/evals/voice/stories.json"
SCRATCH="$ROOT/target/scratch/voice-e2e"
CONTROL_PORT="${VOICE_E2E_CONTROL_PORT:-18081}"
GAP="${VOICE_E2E_GAP:-25}"
# The service explains a dropped voice session in its logs; info is the level
# that shows why, and the test needs it to tell a product fault from a test one.
LOG_LEVEL="${VOICE_E2E_LOG:-info}"
REPEATS=1
STORY_LIST="a,b,c,d"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --stories) STORY_LIST="$2"; shift 2 ;;
    --repeats) REPEATS="$2"; shift 2 ;;
    --control-port) CONTROL_PORT="$2"; shift 2 ;;
    *) echo "usage: $0 [--stories a,b,c,d] [--repeats N] [--control-port P]" >&2; exit 2 ;;
  esac
done

die() { echo "voice_e2e: $*" >&2; exit 1; }

[[ -f "$STORIES_JSON" ]] || die "no story definitions at $STORIES_JSON"
command -v jq >/dev/null || die "jq is required"
command -v docker >/dev/null || die "docker is required"

# Model settings and the voice address, the way voicelive.sh builds it. The
# values are exported for docker run by name; nothing here prints them.
set -a
# shellcheck source=env.sh
. "$ROOT/scripts/env.sh" >/dev/null 2>&1
set +a
[[ -n "${PLANNER_BASE_URL:-}" && -n "${PLANNER_API_KEY:-}" ]] ||
  die "PLANNER_BASE_URL and PLANNER_API_KEY are not set; run '. scripts/env.sh' first"
VOICE_BASE="${PLANNER_BASE_URL%/}"
export VOICE_WS_URL="ws${VOICE_BASE#http}/realtime?model=amphionlive-voicecontrol-9b"
export VOICE_API_KEY="$PLANNER_API_KEY"
unset VOICE_BASE

CONTAINER=""
SOCKET_TMPDIR=""
cleanup() {
  if [[ -n "$CONTAINER" ]]; then
    docker rm -f "$CONTAINER" >/dev/null 2>&1 || true
  fi
  if [[ -n "$SOCKET_TMPDIR" ]]; then
    rm -rf "$SOCKET_TMPDIR"
  fi
}
trap cleanup EXIT

run_story() { # story repeat
  local story=$1 repeat=$2
  local name="voice-e2e-${story}-${repeat}-$$"
  local run_dir="$SCRATCH/runs/${story}-${repeat}-$(date +%s)"
  mkdir -p "$run_dir"

  echo "== story $story, repeat $repeat"
  jq -r ".stories[\"$story\"].description" "$STORIES_JSON" | sed 's/^/   /'

  # The feed plan: the request first, then the trigger for the second clip
  # (stories b and c), then silence while the run goes on. The shim streams
  # at real speed and keeps the server's clock alive with the silence.
  {
    echo "delay 3"
    echo "play request.wav"
    local trigger
    trigger=$(jq -r ".stories[\"$story\"].trigger // empty" "$STORIES_JSON")
    if [[ -n "$trigger" ]]; then
      echo "wait $trigger 180"
      echo "play $trigger.wav"
    fi
    echo "silence 600"
  } >"$run_dir/plan.txt"

  # Copy the fixture clips under the names the plan and the report use.
  while read -r source target; do
    [[ -f "$FIXTURES/$source" ]] || die "clip $source is missing from $FIXTURES"
    cp "$FIXTURES/$source" "$run_dir/$target"
  done < <(jq -r ".stories[\"$story\"].clips | to_entries[] | \"\(.value) \(.key)\"" "$STORIES_JSON")

  jq --arg s "$story" '{checks: .stories[$s].checks}' "$STORIES_JSON" >"$run_dir/checks.json"

  # The service config: voice on, frames off to keep the disk small.
  cat >"$run_dir/config.toml" <<'CONFIG'
[voice]
enabled = true

[recorder]
save_frames = false
CONFIG

  rm -rf "$run_dir/triggers" "$run_dir/messages.jsonl" "$run_dir/feed.log" \
    "$run_dir/hello-computer.sock" "$run_dir/state.json" "$run_dir/container-logs"
  # Docker would create a missing bind-mount source as root, which the
  # container user could not write; make it here as the host user first.
  mkdir -p "$run_dir/container-logs"

  # An optional agent binary to run instead of the image's, mounted over
  # /opt/hello/bin/agent: a static musl binary runs unchanged inside the
  # container, so the stories test an unreleased build.
  local agent_mount=()
  if [[ -n "${VOICE_E2E_AGENT:-}" ]]; then
    [[ -f "$VOICE_E2E_AGENT" ]] || die "VOICE_E2E_AGENT $VOICE_E2E_AGENT is not a file"
    [[ -x "$VOICE_E2E_AGENT" ]] || die "VOICE_E2E_AGENT $VOICE_E2E_AGENT is not executable"
    agent_mount=(-v "$VOICE_E2E_AGENT:/opt/hello/bin/agent:ro")
  fi

  # The client connects to the socket over its host path, and a path over the
  # 108-character AF_UNIX limit cannot be connected to at all (EINVAL); a
  # long checkout path hits that. When the socket path would be over 100
  # characters it lives in a short mktemp directory of its own instead,
  # mounted at /sockets.
  local socket_path="$run_dir/hello-computer.sock"
  local socket_in_container="/e2e/hello-computer.sock"
  local extra_mounts=()
  if [[ ${#socket_path} -gt 100 ]]; then
    SOCKET_TMPDIR=$(mktemp -d)
    socket_path="$SOCKET_TMPDIR/hello-computer.sock"
    socket_in_container="/sockets/hello-computer.sock"
    extra_mounts=(-v "$SOCKET_TMPDIR:/sockets")
  fi

  echo "   starting $IMAGE as $name"
  # The service creates its socket mode 0600 and the recorder writes into the
  # mount, so the container has to run as the user that owns the scratch
  # directory; the image's own user (uid 1002) could not. The image's
  # /tmp/.X11-unix belongs to that uid 1002 user too; as the host user Xvfb
  # could not bind there and the agent's X11 backend got connection refused,
  # so a world-writable tmpfs lets Xvfb bind again.
  CONTAINER=$(docker run -d --name "$name" \
    --user "$(id -u):$(id -g)" \
    --tmpfs /tmp/.X11-unix:rw,mode=1777 \
    -e PLANNER_BASE_URL -e PLANNER_API_KEY \
    -e VOICE_WS_URL -e VOICE_API_KEY \
    -e "HELLO_COMPUTER_SOCKET=$socket_in_container" \
    -e VOICE_FEED_PLAN=/e2e/plan.txt \
    -e VOICE_FEED_LOG=/e2e/feed.log \
    -e RUNS_DIR=/e2e/runs \
    -e RUST_LOG="$LOG_LEVEL" \
    -v "$run_dir:/e2e" \
    -v "$run_dir/container-logs:/var/log/hello" \
    -v "$ROOT/scripts/voice_e2e/pw-record:/usr/local/bin/pw-record:ro" \
    "${agent_mount[@]}" \
    "${extra_mounts[@]}" \
    -p "127.0.0.1:${CONTROL_PORT}:8081" \
    "$IMAGE" agent serve --config /e2e/config.toml) || die "docker run failed"

  # The entrypoint brings the desktop up first; the socket appears when the
  # service binds it.
  local waited=0
  while [[ $waited -lt 240 ]]; do
    if [[ -S "$socket_path" ]]; then break; fi
    if ! docker inspect -f '{{.State.Running}}' "$CONTAINER" 2>/dev/null | grep -q true; then
      docker logs "$CONTAINER" >"$run_dir/serve.log" 2>&1 || true
      die "the container exited before the service bound its socket; see $run_dir/serve.log"
    fi
    sleep 0.5
    waited=$((waited + 1))
  done
  [[ -S "$socket_path" ]] ||
    die "the service did not bind its socket within 120 s"

  local client_status=0
  local trigger_args=()
  local trigger
  trigger=$(jq -r ".stories[\"$story\"].trigger // empty" "$STORIES_JSON")
  if [[ -n "$trigger" ]]; then
    trigger_args=(--trigger "$trigger")
  fi
  node "$ROOT/scripts/voice_e2e/client.mjs" \
    --socket "$socket_path" \
    --out "$run_dir/messages.jsonl" \
    --story "$story" \
    --triggers "$run_dir/triggers" \
    "${trigger_args[@]}" \
    --timeout 300 || client_status=$?

  # The mock state lives in the container, so read and check it before
  # stopping the container.
  local checks_status=0 report_status=0 report_out=""
  if curl -fsS --max-time 10 "http://127.0.0.1:${CONTROL_PORT}/__state/mail" \
    >"$run_dir/state.json" 2>/dev/null; then
    node "$ROOT/scripts/voice_e2e/checks.mjs" --state "$run_dir/state.json" \
      --checks "$run_dir/checks.json" | sed 's/^/   /' || checks_status=$?
  else
    echo "   FAIL: could not read the mock state" >&2
    checks_status=1
  fi
  if [[ -s "$run_dir/feed.log" && -s "$run_dir/messages.jsonl" ]]; then
    report_out=$(node "$ROOT/scripts/voice_e2e/report.mjs" --story "$story" \
      --feed "$run_dir/feed.log" --messages "$run_dir/messages.jsonl") || report_status=$?
    echo "$report_out" | sed 's/^/   /'
    echo "$report_out" >"$run_dir/report.txt"
  else
    echo "   FAIL: the feed or message log is missing" >&2
    report_status=1
  fi

  docker logs "$CONTAINER" >"$run_dir/serve.log" 2>&1 || true
  docker rm -f "$CONTAINER" >/dev/null 2>&1 || true
  CONTAINER=""

  if [[ ! -s "$run_dir/messages.jsonl" ]]; then
    echo "   FAIL: no service messages were recorded" >&2
    return 1
  fi

  # The one-line summary for the final table: the timings the report found.
  local timings
  timings=$(echo "$report_out" | grep -E "ms \(|: [0-9]+ ms" | tr '\n' '; ' | sed 's/ (limit [0-9]* ms)//g')
  RESULTS+=("$story#$repeat|$( [[ $client_status -eq 0 && $checks_status -eq 0 && $report_status -eq 0 ]] && echo PASS || echo FAIL )|$timings")

  if [[ $client_status -eq 0 && $checks_status -eq 0 && $report_status -eq 0 ]]; then
    echo "   PASS (logs in $run_dir)"
    return 0
  fi
  echo "   FAIL: client=$client_status checks=$checks_status report=$report_status (logs in $run_dir)"
  return 1
}

declare -a RESULTS=()
overall=0
first=1
for story in ${STORY_LIST//,/ }; do
  jq -e ".stories[\"$story\"]" "$STORIES_JSON" >/dev/null || die "no story $story"
  for ((repeat = 1; repeat <= REPEATS; repeat++)); do
    if [[ $first -eq 0 ]]; then
      # The live voice server takes one session at a time and needs at least
      # 22 s between them.
      echo "   waiting ${GAP}s before the next live voice session"
      sleep "$GAP"
    fi
    first=0
    if run_story "$story" "$repeat"; then
      : # run_story records its own result line
    else
      overall=1
    fi
  done
done

echo
echo "== summary"
printf '   %-10s %-6s %s\n' "story" "result" "timings"
for result in "${RESULTS[@]}"; do
  IFS='|' read -r name status timings <<<"$result"
  printf '   %-10s %-6s %s\n' "$name" "$status" "${timings:-none}"
done
exit $overall