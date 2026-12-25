# Run: python3 -I evals/offline/expected_change.py LIST RUN...   (LIST: "run/dir TAB task" of the runs the recipes came from)
# Offline (E52): the recipe's own run says how much of the screen each step changed. Does a step of the chain that changes
# far more or less than it did there give a failed run away? Only steps the recipe carried out itself are looked at.
import collections as C, glob, json, os, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
def steps(f):
    ev = [json.loads(l) for l in open(f)]; asked = {e["tick"] for e in ev if e["event"] == "planner_response"}
    diff = {e["tick"]: e["changed"] for e in ev if e["event"] == "screen_diff"}; o = [e for e in ev if e["event"] == "oracle_result"]
    return [(e["action"]["action"], e["target"].strip().lower(), diff.get(e["tick"]), e["tick"] in asked) for e in ev if e["event"] == "action_exec"], bool(o and o[0]["passed"]), bool(o and "infrastructure" in o[0]["detail"])
want = {}
for l in open(sys.argv[1]):
    x, k = l.rstrip("\n").split("\t"); q = C.defaultdict(list)
    for a, t, d, _ in steps(R + x + "/trace.jsonl")[0]: q[a, t].append(d)
    want[k] = q
rows = []
for run in sys.argv[2:]:
    card = json.load(open(R + run + "/scorecard.json")) if os.path.exists(R + run + "/scorecard.json") else {"results": []}
    for r in card["results"]:
        k = r["scenario_id"]; f = R + run + "/" + r["run_dir"].rstrip("/").split("/")[-1] + "/trace.jsonl"
        if k not in want or not os.path.exists(f): continue
        S, ok, infra = steps(f)
        if infra: continue
        seen = C.Counter(); worst = 0; n = 0; odd = []
        for a, t, d, asked in S:
            if asked or d is None or not want[k].get((a, t)): continue
            w = want[k][a, t][min(seen[a, t], len(want[k][a, t]) - 1)]; seen[a, t] += 1
            if w is None: continue
            n += 1; ratio = max((d + .002) / (w + .002), (w + .002) / (d + .002)); worst = max(worst, ratio)
            if ratio > 3: odd.append((t[:40], round(w, 4), round(d, 4)))
        rows.append((ok, worst, n, k, odd))
print(len(rows), "runs with recipe steps,", sum(r[2] for r in rows), "steps,", sum(not r[0] for r in rows), "runs failed")
for limit in (1.5, 2, 3, 5, 10):
    hit = [r for r in rows if r[1] > limit]; print(f"a step off by more than {limit}x: {sum(not r[0] for r in hit)} of {sum(not r[0] for r in rows)} failed runs, {sum(r[0] for r in hit)} of {sum(r[0] for r in rows)} passed runs")
for r in rows:
    if not r[0]: print("failed", r[3], f"worst {r[1]:.1f}x", r[4][:4])
