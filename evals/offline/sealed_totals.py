# Run: python3 evals/offline/sealed_totals.py SET SIDE SIDE ...   (reads runs/sealed/sealed-SET-SIDE)
# Totals only, for tasks nobody may look at: no task name, goal or failure text is ever printed.
import json, os, random, statistics as S, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/sealed/"
set_, sides, T = sys.argv[1], sys.argv[2:], {}
for side in sides:
    t = {}; infra = 0
    for r in json.load(open(f"{R}sealed-{set_}-{side}/scorecard.json"))["results"]:
        if r.get("infra_error"): infra += 1; continue
        t.setdefault(r["scenario_id"], []).append((r["passed"], r["duration_ms"] / 1000))
    T[side] = t; runs = [x for v in t.values() for x in v]
    print(f"{side:8} passed {sum(x[0] for x in runs)}/{len(runs)} on {len(t)} tasks, {sum(all(x[0] for x in v) for v in t.values())} tasks passed every time, mean of all runs {S.mean(x[1] for x in runs):.1f} s, server faults {infra}")
base = sides[0]
for side in sides[1:]:
    a, b = T[base], T[side]; both = [k for k in a if k in b and any(x[0] for x in a[k]) and any(x[0] for x in b[k])]
    m = lambda d, k: S.mean(x[1] for x in d[k] if x[0])
    p = [(m(a, k), m(b, k)) for k in both]; rnd = random.Random(1)
    draw = sorted(sum(y for _, y in q) / sum(x for x, _ in q) - 1 for q in ([rnd.choice(p) for _ in p] for _ in range(4000)))
    print(f"{base} -> {side}: on the {len(p)} tasks both pass {sum(y for _, y in p) / sum(x for x, _ in p) - 1:+.1%}, 90% of the draws between {draw[200]:+.1%} and {draw[3800]:+.1%}")
