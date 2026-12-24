# Run: . scripts/env.sh; uv run --no-project --with pillow python evals/offline/upload_time.py [ROUNDS]
# Needs recorded screens in runs/local, which are not in git.
# How long does it take only to SEND a conversation with 1, 8, 20 or 40 pictures? The same body is sent twice:
# with a model name that does not exist, so the server reads it all, computes nothing and refuses (pure transfer),
# and with the planner and room for a single token (transfer, reading the pictures and the prompt).
import base64, glob, io, json, os, random, statistics as S, sys, time, urllib.error, urllib.request
from PIL import Image
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BASE, KEY = os.environ["PLANNER_BASE_URL"].rstrip("/"), os.environ["PLANNER_API_KEY"]
MODEL = os.environ.get("PLANNER_MODEL", "mistral-5-nano-95b-a7b")
files = sorted(glob.glob(ROOT + "/runs/local/p10-reg-*/2026*/frames/*_raw.png")); random.Random(3).shuffle(files)

def url(path):
    b = io.BytesIO(); Image.open(path).convert("RGB").save(b, "JPEG", quality=90)
    return "data:image/jpeg;base64," + base64.b64encode(b.getvalue()).decode()

def send(pics, model):
    parts = [p for u in pics for p in ({"type": "text", "text": "Screen:"}, {"type": "image_url", "image_url": {"url": u}})]
    body = json.dumps({"model": model, "max_tokens": 1, "messages": [{"role": "user", "content": parts}]}).encode()
    rq = urllib.request.Request(BASE + "/chat/completions", body, {"Content-Type": "application/json", "Authorization": "Bearer " + KEY})
    t = time.time(); code = 200
    try: r = json.load(urllib.request.urlopen(rq, timeout=120)); cached = (r["usage"].get("prompt_tokens_details") or {}).get("cached_tokens") or 0
    except urllib.error.HTTPError as e: e.read(); code, cached = e.code, 0
    return time.time() - t, len(body) / 1e6, code, cached

pics = [url(f) for f in files[:40]]; R = {}
for i in range(int(sys.argv[1]) if len(sys.argv) > 1 else 5):
    for n in random.sample((1, 8, 20, 40), 4):
        for what, model in (("refused", "no-such-model"), ("one token", MODEL), ("one token again", MODEL)):
            R.setdefault((n, what), []).append(send(pics[:n], model))
print("pictures, what: size, median, slowest, answers, from the cache")
for (n, what), v in sorted(R.items()):
    print(f"{n:3} {what:16} {v[0][1]:5.1f} MB  {S.median(x[0] for x in v):6.2f} s  {max(x[0] for x in v):6.2f} s  {sorted({x[2] for x in v})}  {S.median(x[3] for x in v):.0f}")
