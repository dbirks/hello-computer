# Run: . scripts/env.sh; uv run --no-project --with pillow python evals/offline/valen_done_check.py
# Add the word second for a new sample that leaves out the first one.
# E20 offline: can Valen tell that a task is finished, so that Mistral need not be asked at the end?
# finished   = the last screen of a run that passed.
# one before = the screen on which that run took its last click, key or text: one step is still missing.
# earlier    = a random screen before that one.
# wrong done = the last screen of a run in which Mistral said "done" and the checks failed.
import base64, collections as C, concurrent.futures as F, glob, io, json, os, random, statistics as S, sys, time, urllib.request
from PIL import Image
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
base, key = os.environ["VALEN_BASE_URL"].rstrip("/"), os.environ["VALEN_API_KEY"]
random.seed(5)
def jpg(f):
    b = io.BytesIO(); Image.open(f).convert("RGB").save(b, "JPEG", quality=90)
    return {"url": "data:image/jpeg;base64," + base64.b64encode(b.getvalue()).decode()}
rows = C.defaultdict(lambda: C.defaultdict(list))
for p in sorted(glob.glob(ROOT + "/runs/local/*/*/trace.jsonl")):
    if any(x in p for x in ("hold", "unseen")): continue
    try: ev = [json.loads(l) for l in open(p)]
    except ValueError: continue
    res = next((e for e in ev if e["event"] == "oracle_result"), None); fin = next((e for e in ev if e["event"] == "run_finished"), None)
    if not res or not fin or not fin["outcome"].startswith("done"): continue
    goal, said, acts, done, snap = "", [], [], [], {}
    for e in ev:
        if e["event"] == "run_started": goal = e["goal"]
        elif e["event"] == "user_update": said.append(e["text"])
        elif e["event"] == "ledger": done.append(e.get("line") or e.get("entry") or e.get("text") or "")
        elif e["event"] == "action_exec":
            snap[e["tick"]] = (list(said), list(done))
            if e["action"]["action"] not in ("scroll", "hover", "wait"): acts.append(e["tick"])
    if not acts: continue
    frames = sorted(glob.glob(os.path.dirname(p) + "/frames/tick_*_raw.png"))
    if not frames: continue
    end = int(os.path.basename(frames[-1])[5:8])
    if end <= acts[-1]: continue
    f = lambda t: os.path.dirname(p) + f"/frames/tick_{t:03}_raw.png"
    if res["passed"]:
        rows["finished"][goal].append((goal, said, done, f(end)))
        if os.path.exists(f(acts[-1])): rows["one before"][goal].append((goal, *snap[acts[-1]], f(acts[-1])))
        early = [t for t in snap if t < acts[-1] and os.path.exists(f(t))]
        if early: t = random.choice(early); rows["earlier"][goal].append((goal, *snap[t], f(t)))
    else: rows["wrong done"][goal].append((goal, said, done, f(end)))
J = []
for kind, n in (("finished", 6), ("one before", 6), ("earlier", 3), ("wrong done", 8)):  # at most n per task, so no task dominates
    for g, v in rows[kind].items(): J += [(kind, r) for r in random.sample(v, min(n, len(v)))]
if len(sys.argv) > 1:  # "second": the same draw is made first and left out, then an equally large new one is taken
    used = {r[3] for _, r in J}; J = []
    for kind, n in (("finished", 6), ("one before", 9), ("earlier", 6), ("wrong done", 8)):
        for g, v in rows[kind].items():
            v = [r for r in v if r[3] not in used]; J += [(kind, r) for r in random.sample(v, min(n, len(v)))]
print("available", {k: (sum(map(len, v.values())), "tasks", len(v)) for k, v in rows.items()}, "| asked", C.Counter(k for k, _ in J))
random.shuffle(J)
Q = {"all done": "Is everything the user asked for finished now?",
     "visible": "Does this screen show that the last thing the user asked for has happened?",
     "left": "Is there still something the user asked for that has not been done?"}
def ask(j):
    kind, (goal, said, done, f) = j
    st = f"The user asked: {goal}\n" + "".join(f"Then the user said: {u}\n" for u in said) + "Done so far:\n" + "\n".join(done[-25:])
    b = {"model": "valen-decision-1-5-9b", "state": st, "images": [jpg(f)], "questions": {k: {"type": "noul", "instructions": v} for k, v in Q.items()}}
    r = urllib.request.Request(base + "/systemone", json.dumps(b).encode(), {"Content-Type": "application/json", "Authorization": "Bearer " + key}); t = time.time()
    try: a = json.load(urllib.request.urlopen(r, timeout=15))["answers"]
    except Exception as e: print("error", type(e).__name__, getattr(e, "code", ""), flush=True); return None
    a = {k: a[k].get("probability", a[k].get("noul")) for k in Q}; a["left"] = 1 - a["left"]
    return kind, a, time.time() - t, goal, f
with F.ThreadPoolExecutor(2) as ex: R = [r for r in ex.map(ask, J) if r]
print(f"answered {len(R)}, median {S.median(r[2] for r in R):.2f} s")
score = {**{q: (lambda a, q=q: a[q]) for q in Q}, "lowest of three": lambda a: min(a.values())}
for n, k in score.items():
    g = [k(r[1]) for r in R if r[0] == "finished"]; b = [k(r[1]) for r in R if r[0] != "finished"]
    print(f"{n:16} AUC {S.mean((x > y) + .5 * (x == y) for x in g for y in b):.2f}")
    for l in (.5, .7, .8, .9, .95, .98):
        print(f"   at least {l}: finished {S.mean(x >= l for x in g):4.0%} | " + " | ".join(f"{c} {S.mean(k(r[1]) >= l for r in R if r[0] == c):4.0%}" for c in ("one before", "earlier", "wrong done") if any(r[0] == c for r in R)))
print("called done although it was not (lowest of three >= .9), per task:")
for (c, g), n in C.Counter((r[0], r[3][:70]) for r in R if r[0] != "finished" and min(r[1].values()) >= .9).most_common(12): print("  ", n, c, "|", g)
