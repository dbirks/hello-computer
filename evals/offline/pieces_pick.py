# Run: . scripts/env.sh; uv run --no-project --with pillow python evals/offline/pieces_pick.py
# Needs the recorded runs in runs/local, which are not in git.
# Offline (E32), second half: code offers the steps that followed the last step in OTHER tasks of the same
# program. Does Valen pick the one that was really done next, and does it say "none" when none fits?
# Rule: with one limit, chosen on half of the tasks, at least 25% of all steps in the other half get a
# piece, and at least 95% of those are the right one.
import base64, collections as C, concurrent.futures as F, glob, io, json, os, random, re, statistics as S, time, urllib.request
from PIL import Image
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/"
src = open(ROOT + "evals/offline/pieces.py").read()
exec(src[src.index("STOP ="):src.index("runs = C.defaultdict")])  # words, step, same
BASE, KEY = os.environ["VALEN_BASE_URL"].rstrip("/"), os.environ["VALEN_API_KEY"]
R = ROOT + "runs/local/"
def show(s, name):
    k, w, x = s
    if k == "press": return "press " + " ".join(sorted(w))
    if k == "scroll": return "scroll " + next(iter(w))
    return f"type what the goal asks for into {name}" if k == "type" else f"{k} {name}"
runs = C.defaultdict(list)
for arm in ("final-regression", "chain2-direct-b", "short-base-a", "shortb-base-a", "undo6-base", "undob6-base", "goal-base2", "t1-direct"):
    if not os.path.exists(R + arm + "/scorecard.json"): print("no scorecard:", arm); continue
    for r in json.load(open(R + arm + "/scorecard.json"))["results"]:
        if not r.get("passed") or not r.get("run_dir"): continue
        d = R + arm + "/" + r["run_dir"].rstrip("/").split("/")[-1]
        if not os.path.exists(d + "/trace.jsonl"): continue
        ev = [json.loads(l) for l in open(d + "/trace.jsonl")]
        if any(e["event"] == "user_update" for e in ev): continue
        goal = next(e["goal"] for e in ev if e["event"] == "run_started")
        s = [(step(e), show(step(e), e.get("target") or ""), f"{d}/frames/tick_{e['tick']:03}_raw.png") for e in ev if e["event"] == "action_exec" and e["action"]["action"] != "wait"]
        runs[re.sub(r"-sib$", "", r["scenario_id"])].append((goal, s))
J, total = [], C.Counter()
random.seed(5)
for task, rs in runs.items():
    lib = [s for t, o in runs.items() if t != task and t.split("-")[0] == task.split("-")[0] for _, s in o]
    for goal, s in rs[:2]:
        for i in range(1, len(s)):
            total[task] += 1
            if not os.path.exists(s[i][2]): continue
            cand = []
            for o in lib:
                for j in range(len(o) - 1):
                    if same(o[j][0], s[i - 1][0]):
                        n = o[j + 1]
                        for c in cand:
                            if same(c[0], n[0]): c[2] += 1; break
                        else: cand.append([n[0], n[1], 1])
            cand = sorted(cand, key=lambda c: -c[2])[:6]
            if cand: J.append((task, goal, [x[1] for x in s[:i]], s[i], cand))
def ask(job):
    task, goal, done, true, cand = job
    im = Image.open(true[2]).convert("RGB"); b = io.BytesIO(); im.save(b, "JPEG", quality=90)
    crit = {f"o{i}": c[1] for i, c in enumerate(cand)}; crit["none"] = "None of these is the right next step for this goal on this screen."
    q = {"next": {"type": "choice", "instructions": "Which single action should be done next on this screen to reach the goal? Deal with anything that covers the page first.", "criteria": crit}}
    body = {"model": "valen-decision-1-5-9b", "state": f"Goal: {goal}\nDone so far:\n" + "\n".join(done), "images": [{"url": "data:image/jpeg;base64," + base64.b64encode(b.getvalue()).decode()}], "questions": q}
    rq = urllib.request.Request(BASE + "/systemone", json.dumps(body).encode(), {"Content-Type": "application/json", "Authorization": "Bearer " + KEY}); t = time.time()
    try: p = json.load(urllib.request.urlopen(rq, timeout=15))["answers"]["next"]["probabilities"]
    except Exception as e: print("  error", type(e).__name__, flush=True); return None
    k = max(p, key=p.get); right = next((f"o{i}" for i, c in enumerate(cand) if same(c[0], true[0])), "none")
    return task, k, right, p[k], time.time() - t, crit[k], true[1]
with F.ThreadPoolExecutor(3) as ex: A = [a for a in ex.map(ask, J) if a]
print(f"{len(runs)} tasks, {sum(total.values())} steps, {len(J)} with candidates, {len(A)} answered, median {S.median(a[4] for a in A):.2f} s")
print(f"right piece among the candidates {S.mean(a[2] != 'none' for a in A):.0%}; Valen right in all {S.mean(a[1] == a[2] for a in A):.0%}")
tasks = sorted(runs); half = set(tasks[::2])
def score(ts, lo):
    g = [a for a in A if a[0] in ts and a[1] != "none" and a[3] >= lo]
    return len(g) / sum(total[t] for t in ts), S.mean(a[1] == a[2] for a in g) if g else 0, len(g)
for name, ts in (("half to choose on", half), ("other half", set(tasks) - half)):
    print(name, "|", " | ".join(f"{lo}: {c:.0%} of steps, {r:.0%} right" for lo in (.5, .7, .8, .9, .95, .98) for c, r, _ in [score(ts, lo)]))
for a in [a for a in A if a[1] != a[2] and a[3] >= .9][:14]: print("   wrong:", a[0][:30], "| said:", a[5][:52], "| was:", a[6][:52], f"p={a[3]:.2f}")
