#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
image=mcr.microsoft.com/playwright:v1.66.0-noble
binary=target/x86_64-unknown-linux-musl/release/examples/x11_smoke
scratch=target/scratch/x11-smoke
mkdir -p "$scratch"
rm -f "$scratch/smoke.png" "$scratch/smoke.log"
docker image inspect "$image" >/dev/null
cargo build --release --locked --target x86_64-unknown-linux-musl -p os-backend --example x11_smoke

container="hello-x11-smoke-$$-$RANDOM"
cleanup() {
    docker rm -f "$container" >/dev/null 2>&1 || true
}
trap cleanup EXIT

timeout 180 docker run --rm -i --name "$container" \
    --entrypoint bash \
    -e DISPLAY=:99 -e HELLO_SANDBOX=1 \
    -v "$PWD/$binary:/opt/x11_smoke:ro" \
    -v "$PWD/$scratch:/work" \
    "$image" -s <<'CONTAINER'
set -euo pipefail
export DISPLAY=:99
export HELLO_SANDBOX=1

Xvfb :99 -screen 0 1280x800x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
xvfb_pid=$!
chrome_pid=
cleanup() {
    if [ -n "$chrome_pid" ]; then
        kill "$chrome_pid" 2>/dev/null || true
        wait "$chrome_pid" 2>/dev/null || true
    fi
    kill "$xvfb_pid" 2>/dev/null || true
    wait "$xvfb_pid" 2>/dev/null || true
}
trap cleanup EXIT

for _ in $(seq 1 50); do
    [ -S /tmp/.X11-unix/X99 ] && break
    sleep 0.1
done
if [ ! -S /tmp/.X11-unix/X99 ]; then
    cat /tmp/xvfb.log
    exit 1
fi

cat >/work/page.html <<'HTML'
<!doctype html>
<meta charset="utf-8">
<input id="q" autofocus oninput="document.title=this.value">
<script>window.onload=()=>document.getElementById('q').focus();</script>
HTML

debug_port=$((9000 + RANDOM % 1000))
/ms-playwright/chromium-1259/chrome-linux64/chrome \
    --no-sandbox --user-data-dir=/tmp/p --disable-dev-shm-usage --disable-gpu \
    --no-first-run --remote-debugging-port="$debug_port" \
    file:///work/page.html >/tmp/chrome.log 2>&1 &
chrome_pid=$!

for _ in $(seq 1 100); do
    if curl -fsS "http://127.0.0.1:$debug_port/json/list" >/work/tabs.json 2>/dev/null; then
        break
    fi
    sleep 0.1
done
if [ ! -s /work/tabs.json ]; then
    cat /tmp/chrome.log
    exit 1
fi
sleep 1
/opt/x11_smoke /work/smoke.png | tee /work/smoke.log

expected='héllo ✓ wörld'
for _ in $(seq 1 50); do
    title=$(curl -fsS "http://127.0.0.1:$debug_port/json/list" 2>/dev/null | node -e '
        let input = "";
        process.stdin.on("data", chunk => input += chunk);
        process.stdin.on("end", () => {
            const tabs = JSON.parse(input);
            const page = tabs.find(tab => tab.type === "page");
            if (!page) process.exit(1);
            process.stdout.write(page.title);
        });
    ' 2>/dev/null || true)
    if [ "$title" = "$expected" ]; then
        echo "TYPED_TEXT=$title"
        exit 0
    fi
    sleep 0.1
done
echo "expected title: $expected; got: $title" >&2
cat /tmp/chrome.log >&2
exit 1
CONTAINER
