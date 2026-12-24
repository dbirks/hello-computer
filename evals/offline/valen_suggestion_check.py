# Run: . scripts/env.sh; uv run --no-project --with pillow python evals/offline/valen_suggestion_check.py FOLDER
# Offline (E10c): a bare name was typed as recipient and Enter comes next. Does Valen see whether a suggestion is
# on the screen? FOLDER is made by tools/suggestion_pictures.mjs. Rule: the first question is wrong at 0.5 in at
# most 1 of 20 pictures. The second question is only there for comparison.
import base64, concurrent.futures as F, io, json, os, statistics as S, sys, time, urllib.request
from PIL import Image
BASE, KEY, D = os.environ["VALEN_BASE_URL"].rstrip("/"), os.environ["VALEN_API_KEY"], sys.argv[1]
Q = {"list": "Is a list of suggested contacts open directly below the recipient field?",
     "address": "Is an email address shown on a suggestion directly below the recipient field?"}
def ask(p):
    b = io.BytesIO(); Image.open(f"{D}/{p['f']}").convert("RGB").save(b, "JPEG", quality=90)
    body = {"model": "valen-decision-1-5-9b", "state": f"The agent typed \"{p['typed']}\" into the recipient field of a new email.",
            "images": [{"url": "data:image/jpeg;base64," + base64.b64encode(b.getvalue()).decode()}],
            "questions": {k: {"type": "noul", "instructions": v} for k, v in Q.items()}}
    rq = urllib.request.Request(BASE + "/systemone", json.dumps(body).encode(), {"Content-Type": "application/json", "Authorization": "Bearer " + KEY}); t = time.time()
    a = json.load(urllib.request.urlopen(rq, timeout=15))["answers"]
    return p, {k: a[k].get("probability", a[k].get("noul")) for k in Q}, time.time() - t
with F.ThreadPoolExecutor(2) as ex: R = list(ex.map(ask, json.load(open(D + "/list.json"))))
print(f"{len(R)} pictures, {sum(p['shown'] for p, _, _ in R)} with a suggestion, median {S.median(t for *_, t in R):.2f} s")
for k in Q:
    w = [(p["f"], p["typed"], p["shown"], round(a[k], 3)) for p, a, _ in R if (a[k] >= .5) != p["shown"]]
    print(f"  {k}: wrong {len(w)} of {len(R)}; lowest with {min(a[k] for p, a, _ in R if p['shown']):.3f}, highest without {max(a[k] for p, a, _ in R if not p['shown']):.3f}", w[:8])
