# Run: . scripts/env.sh; uv run --no-project --with pillow python evals/offline/smaller_pictures.py [STEPS [SKIP]]
# Needs the recorded runs in runs/local, which are not in git, and a planner server nobody else is using.
# Offline (E15): the planner gets recorded screens of passed runs in full size (twice, to see how much it varies
# by itself; saved a touch differently, or the server would answer from its cache), at three quarters and at half the width. One call at a time, sizes in a new order for every screen.
# Rule: a size goes on when it hits at least 97% as many targets as "full again" and its median call is at least
# 0.1 s shorter.
import os, re, sys, statistics as S, random, collections, io, json, base64, time, urllib.request
from PIL import Image
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
src = open(ROOT + "/evals/offline/qwen_positions.py").read()
exec(src[src.index("import os"):src.index("def call(job)")].replace("os.path.abspath(__file__)", "ROOT + '/evals/offline/x'"))  # jobs, schema, OLD, NEAR
MODEL = os.environ.get("PLANNER_MODEL", "mistral-5-nano-95b-a7b")
SIZES = {"full": 1.0, "full again": 1.0, "3/4": 0.75, "1/2": 0.5}

def call(job, scale, quality):
    prompt, img, at, target = job
    im = Image.open(img).convert("RGB"); b = io.BytesIO()
    if scale < 1: im = im.resize((round(im.width * scale), round(im.height * scale)), Image.LANCZOS)
    im.save(b, "JPEG", quality=quality); system, user = prompt.split(OLD, 1)
    body = {"model": MODEL, "max_tokens": 3000, "temperature": 1.0, "top_p": 1.0, "reasoning_effort": "low",
            "messages": [{"role": "system", "content": system + OLD},
                         {"role": "user", "content": [{"type": "text", "text": user.strip()}, {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + base64.b64encode(b.getvalue()).decode()}}]}],
            "response_format": {"type": "json_schema", "json_schema": {"name": "next_action", "strict": True, "schema": schema(None, None)}}}
    rq = urllib.request.Request(BASE + "/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json", "Authorization": "Bearer " + KEY})
    t = time.time()
    try: r = json.load(urllib.request.urlopen(rq, timeout=60)); a = json.loads(r["choices"][0]["message"]["content"])
    except Exception as e: return "error " + type(e).__name__, 0, 0, 0
    kind = "other action" if a["action"] not in ("click", "double_click", "hover", "type") else "hit" if abs(a["x"] / 1000 - at["x"]) <= NEAR and abs(a["y"] / 1000 - at["y"]) <= NEAR else "elsewhere"
    return kind, time.time() - t, r["usage"]["prompt_tokens"], (r["usage"].get("prompt_tokens_details") or {}).get("cached_tokens") or 0

J, rnd = jobs(), random.Random(15); R = collections.defaultdict(list)
for j in J:
    for n in rnd.sample(list(SIZES), len(SIZES)): R[n].append(call(j, SIZES[n], 89 if n == "full again" else 90))
print(f"{len(J)} screens, {MODEL}")
base = sum(x[0] == "hit" for x in R["full again"])
for n, r in R.items():
    c = collections.Counter(x[0] for x in r); t = [x[1] for x in r if x[1]]
    print(f"{n:10} hit {c['hit']} ({c['hit'] / max(base, 1):.0%} of full again) {dict(c)}; median {S.median(t):.2f} s; prompt {S.median(x[2] for x in r if x[2]):.0f} tokens, {S.mean(x[3] / x[2] for x in r if x[2]):.0%} from the cache")
