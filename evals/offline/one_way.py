# Run: python3 -I evals/offline/one_way.py BASE[,BASE2] DESIGN[,DESIGN2]
# E57: how much time is left when a recipe is left for good at the first help? BASE ran without recipes, DESIGN with.
# For every DESIGN run: the time until the first call to the planner, plus the share of a BASE run that is still to do.
# Share = 1 - recipe steps done by then / steps of the recipe-free runs of this task (mean of passed runs).
# Two versions: every help ends the recipe; or risky steps (sending, buying) may be asked about without ending it.
# Kind to the idea: the planner takes over without losing time, and it passes as often as without a recipe.
import collections as C, json, os, statistics as S, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
def results(n): return json.load(open(R + n + "/scorecard.json"))["results"]
tot = C.Counter(); by = {}
for bn, dn in zip(sys.argv[1].split(","), sys.argv[2].split(",")):
    base = C.defaultdict(list)
    for r in results(bn):
        if r["passed"]: base[r["scenario_id"]].append((r["duration_ms"] / 1000, r["ticks"]))
    est = C.defaultdict(lambda: ([], []))
    for r in results(dn):
        t = r["scenario_id"]
        if r["infra_error"] or t not in base or not r["run_dir"]: continue
        ev = [json.loads(x) for x in open(R + dn + "/" + os.path.basename(r["run_dir"]) + "/trace.jsonl")]
        full = S.mean(x for x, _ in base[t]); steps = S.mean(x for _, x in base[t])
        why = {}
        for e in ev:
            if e["event"] == "escalation" and not e["reason"].startswith(("fit_", "recipient_look")): why.setdefault(e["tick"], e["reason"].split(" (")[0])
        asked = [e for e in ev if e["event"] == "planner_response"]
        for v, end in enumerate((lambda e: True, lambda e: why.get(e["tick"]) != "risky_step")):
            first = next((e for e in asked if end(e)), None)
            if first is None: est[t][v].append(r["duration_ms"] / 1000); continue
            start = (first["t_ms"] - first["latency_ms"]) / 1000; done = sum(e["event"] == "action_exec" and e["tick"] < first["tick"] for e in ev)
            est[t][v].append(start + full * max(0, 1 - done / steps))
    for t, (a, b) in est.items():
        full = S.mean(x for x, _ in base[t]); by[dn.split("-")[1] + " " + t] = (full, S.mean(a), S.mean(b)); tot["base"] += full; tot["a"] += S.mean(a); tot["b"] += S.mean(b)
for t, (f, a, b) in by.items(): print(f"  {t:46} {f:5.0f} s   {a / f - 1:+5.0%}   {b / f - 1:+5.0%}")
print(f"together {tot['base']:.0f} s; every help ends the recipe {tot['a'] / tot['base'] - 1:+.1%}; risky steps may be asked about {tot['b'] / tot['base'] - 1:+.1%}")
