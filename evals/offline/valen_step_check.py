# Run: . scripts/env.sh; uv run --no-project --with pillow python evals/offline/valen_step_check.py
# Can Valen see, from the screens before and after, that an action did not do its job?
# "Did not work" = the agent did the same thing again within two actions. "Worked" = a step of a
# passed run whose target was used only once. Both labels are approximate.
import base64, collections, concurrent.futures as F, glob, io, json, os, random, statistics as S, time, urllib.request
from PIL import Image
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
base, key = os.environ["VALEN_BASE_URL"].rstrip("/"), os.environ["VALEN_API_KEY"]
random.seed(7)
def jpg(f):
    b = io.BytesIO(); Image.open(f).convert("RGB").save(b, "JPEG", quality=90)
    return {"url": "data:image/jpeg;base64," + base64.b64encode(b.getvalue()).decode()}
def words(e):
    a = e["action"]; t = a.get("text")
    return f'type "{t[:60]}" into {e["target"]}' if t else f'{a["action"].replace("_", " ")} {e["target"]}'
good, bad = [], []
for p in glob.glob(ROOT + "/runs/local/*/*/trace.jsonl"):
    try: ev = [json.loads(l) for l in open(p)]
    except ValueError: continue
    ok = any(e["event"] == "oracle_result" and e["passed"] for e in ev)
    st = [e for e in ev if e["event"] == "action_exec" and e["action"]["action"] in ("click", "fill", "hover")]
    ch = {e["tick"]: e["changed"] for e in ev if e["event"] == "screen_diff"}
    n = collections.Counter(e["target"].lower() for e in st)
    for i, e in enumerate(st):
        fs = [os.path.dirname(p) + f"/frames/tick_{k:03}_raw.png" for k in (e["tick"], e["tick"] + 1)]
        if not all(map(os.path.exists, fs)): continue
        again = any(x["target"].lower() == e["target"].lower() and x["action"]["action"] == e["action"]["action"] for x in st[i+1:i+3])
        row = (words(e), fs, ch.get(e["tick"], 0))
        if again: bad.append(row)
        elif ok and n[e["target"].lower()] == 1: good.append(row)
print("available: worked", len(good), "did not work", len(bad))
J = [(r, 1) for r in random.sample(good, min(45, len(good)))] + [(r, 0) for r in random.sample(bad, min(45, len(bad)))]
random.shuffle(J)
def ask(j):
    (what, fs, ch), lab = j
    q = {"worked": {"type": "noul", "instructions": f'The first image is the screen before the action "{what}", the second is after it. Did the action do what it was meant to do?',
         "criteria": {"true": "The second image shows the result this action should have.", "false": "Nothing relevant changed, or something else happened."}}}
    b = {"model": "valen-decision-1-5-9b", "state": f"Action: {what}", "images": [jpg(f) for f in fs], "questions": q}
    r = urllib.request.Request(base + "/systemone", json.dumps(b).encode(), {"Content-Type": "application/json", "Authorization": "Bearer " + key}); t = time.time()
    try: a = json.load(urllib.request.urlopen(r, timeout=15))["answers"]["worked"]
    except Exception as e: print("error", type(e).__name__, getattr(e, "code", ""), flush=True); return None
    return a.get("probability", a.get("noul")), lab, time.time() - t, what, ch
with F.ThreadPoolExecutor(2) as ex: R = [r for r in ex.map(ask, J) if r]
g, b = [r[0] for r in R if r[1]], [r[0] for r in R if not r[1]]
auc = lambda g, b: S.mean((x > y) + .5 * (x == y) for x in g for y in b)
print(f"answered {len(R)}, median {S.median(r[2] for r in R):.2f}s; AUC Valen {auc(g, b):.2f}, AUC of our pixel change {auc([r[4] for r in R if r[1]], [r[4] for r in R if not r[1]]):.2f}")
for lim in (.2, .3, .5): print(f"  calls it failed below {lim}: catches {S.mean(x < lim for x in b):.0%} of failed, wrongly flags {S.mean(x < lim for x in g):.0%} of good")
for r in sorted((r for r in R if not r[1]), key=lambda r: -r[0])[:8]: print(f"  missed p={r[0]:.2f} change={r[4]:.3f}", r[3][:80])
