# Run: python3 -I evals/offline/pieces.py
# Needs the recorded runs in runs/local, which are not in git. Uses no model.
# Offline (E32): could code know the next step from OTHER tasks in the same program? A step counts as
# known when some passed run of another task did the same step before it and the same step after that.
import collections as C, glob, json, os, re
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
STOP = set("the a an of in on to for with and at button field link icon row option item input text box tab area page left right top bottom sidebar header main card".split())
def words(s): return frozenset(w for w in re.findall(r"[a-z0-9]+", s.lower()) if w not in STOP)
def step(e):
    a = e["action"]; k = {"fill": "type"}.get(a["action"], a["action"])
    if k == "scroll": return (k, frozenset(["down" if a["dy"] > 0 else "up"]), "")
    if k == "press": return (k, words(json.dumps(a["combo"])), "")
    return (k, words(e.get("target") or ""), a.get("text") or "")
def same(p, q):  # same kind, and most words of the two names agree
    if p[0] != q[0]: return False
    if not p[1] or not q[1]: return p[1] == q[1]
    return len(p[1] & q[1]) / len(p[1] | q[1]) >= .5
runs = C.defaultdict(list)
for card in glob.glob(ROOT + "*/scorecard.json"):
    arm = card.split("/")[-2]
    if any(x in arm for x in ("qwen", "aim", "unseen", "holdout", "replay", "both", "delegate", "loops", "ahead")): continue
    for r in json.load(open(card))["results"]:
        if not r.get("passed") or not r.get("run_dir"): continue
        f = ROOT + arm + "/" + r["run_dir"].rstrip("/").split("/")[-1] + "/trace.jsonl"
        if not os.path.exists(f): continue
        ev = [json.loads(l) for l in open(f)]
        goal = next(e["goal"] for e in ev if e["event"] == "run_started") + " " + " ".join(e.get("text", "") for e in ev if e["event"] == "user_update")
        s = [step(e) for e in ev if e["event"] == "action_exec" and e["action"]["action"] != "wait"]
        base = re.sub(r"-(sib|slow|moved|panel)$", "", r["scenario_id"])
        if len(runs[base]) < 6 and len(s) > 1: runs[base].append((goal.lower(), s))
print(len(runs), "tasks,", sum(map(len, runs.values())), "passed runs")
tot = C.Counter(); per = C.defaultdict(C.Counter)
for task, rs in runs.items():
    app = task.replace("long-", "").split("-")[0]
    lib = [s for t, os_ in runs.items() if t != task and t.replace("long-", "").split("-")[0] == app for _, s in os_]
    for goal, s in rs:
        known = [False] * len(s)
        for i in range(1, len(s)):
            nxt = [o[j + 1] for o in lib for j in range(len(o) - 1) if same(o[j], s[i - 1])]
            tot["steps"] += 1; per[app]["steps"] += 1
            if not nxt: continue
            tot["step before is known"] += 1
            hit = [n for n in nxt if same(n, s[i])]
            if not hit: continue
            tot["pair is known"] += 1
            if s[i][2] and s[i][2].lower() not in goal: continue
            known[i] = True; tot["and its text is in the goal"] += 1; per[app]["known"] += 1
            if len(hit) * 2 > len(nxt): tot["and it is the usual next step"] += 1
        tot["in a stretch of two or more"] += sum(known[i] and (known[i - 1] or (i + 1 < len(s) and known[i + 1])) for i in range(len(s)))
for k, v in tot.items(): print(f"{k}: {v} = {v / tot['steps']:.0%}")
for a, c in per.items(): print(f"  {a}: {c['known'] / c['steps']:.0%} of {c['steps']}")
