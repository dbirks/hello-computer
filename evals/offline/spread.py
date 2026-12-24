# Run: python3 -I evals/offline/spread.py BASE[,BASE2] DESIGN[,DESIGN2]
# How sure is a time saving? Draws the runs of each task again 5000 times and gives the middle 90%.
import json, os, random, statistics as S, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
def load(names):
    t = {}
    for n in names.split(","):
        for r in json.load(open(R + n + "/scorecard.json"))["results"]:
            if r["passed"]: t.setdefault(r["scenario_id"], []).append(r["duration_ms"] / 1000)
    return t
a, b = load(sys.argv[1]), load(sys.argv[2]); both = sorted(set(a) & set(b)); random.seed(1); out = []
for _ in range(5000):
    x = sum(S.mean(random.choices(a[t], k=len(a[t]))) for t in both); y = sum(S.mean(random.choices(b[t], k=len(b[t]))) for t in both)
    out.append(y / x - 1)
out.sort(); print(f"{len(both)} tasks, saving {sum(S.mean(b[t]) for t in both) / sum(S.mean(a[t]) for t in both) - 1:+.1%}, 90% of the draws between {out[250]:+.1%} and {out[4750]:+.1%}")
