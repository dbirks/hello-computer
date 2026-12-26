# Run: . scripts/env.sh; uv run --no-project --with pillow python evals/offline/first_call.py [PICTURES]
# E36b, start condition (DECISIONS.md section 86): is the first call of a run at least 25% shorter with Qwen4 than with Mistral?
# The same request to both models in turn: our instructions, one recorded screen, a short answer in JSON. One call at a time.
# Needs recorded screens in runs/local, which are not in git.
import base64, glob, io, json, os, random, re, statistics as S, sys, time, urllib.error, urllib.request
from PIL import Image
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BASE, KEY = os.environ["PLANNER_BASE_URL"].rstrip("/"), os.environ["PLANNER_API_KEY"]
files = sorted(glob.glob(ROOT + "/runs/local/p[45]*-*/2*/frames/*_raw.png")); random.shuffle(files)
rules = re.search(r'r#"(You operate a Linux desktop.*?)"#', open(ROOT + "/crates/core-engine/src/direct.rs").read(), re.S).group(1)
rules += '\nAnswer with JSON only: {"seen": one sentence, "action": word, "target": short name, "x": number, "y": number, "progress": one sentence}'
T = {"mistral-5-nano-95b-a7b": [], "qwen4-35b-a3b": []}; bad = {m: 0 for m in T}; out = {m: [] for m in T}
for f in files[: int(sys.argv[1]) if len(sys.argv) > 1 else 10]:
    b = io.BytesIO(); Image.open(f).convert("RGB").save(b, "JPEG", quality=90); u = "data:image/jpeg;base64," + base64.b64encode(b.getvalue()).decode()
    for m in random.sample(list(T), 2):
        msg = [{"role": "system", "content": rules}, {"role": "user", "content": [{"type": "text", "text": "Goal: Find the settings of this program.\n\nSo far:\nNothing yet."}, {"type": "image_url", "image_url": {"url": u}}]}]
        rq = urllib.request.Request(BASE + "/chat/completions", json.dumps({"model": m, "max_tokens": 1500, "reasoning_effort": "low", "messages": msg}).encode(), {"Content-Type": "application/json", "Authorization": "Bearer " + KEY}); t = time.time()
        try: r = json.load(urllib.request.urlopen(rq, timeout=90)); T[m].append(time.time() - t); out[m].append(r["usage"]["completion_tokens"])
        except (urllib.error.HTTPError, TimeoutError, urllib.error.URLError) as e: bad[m] += 1
for m, v in T.items(): print(f"{m:26} {len(v)} answers, {bad[m]} errors, " + (f"median {S.median(v):.2f} s, from {min(v):.2f} to {max(v):.2f} s, {S.median(out[m]):.0f} tokens written" if v else ""))
a, b = T.values()
if a and b: print(f"Qwen4 against Mistral: {S.median(b) / S.median(a) - 1:+.0%} (needed: -25% or less)")
