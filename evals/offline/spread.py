# Run: python3 -I evals/offline/spread.py BASE[,BASE2] DESIGN[,DESIGN2]
# How sure is a time saving? Two answers, each the middle 90% of 5000 draws:
#   same tasks:  the runs of each task are drawn again. Would these tasks give this again?
#   other tasks: the tasks are drawn again too. Would tasks like these give this?   <- the one to quote for a claim
import json, os, random, statistics as S, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
def load(names):
    t = {}
    for n in names.split(","):
        for r in json.load(open(R + n + "/scorecard.json"))["results"]:
            if r["passed"]: t.setdefault(r["scenario_id"], []).append(r["duration_ms"] / 1000)
    return t
def draws(pick):
    out = []
    for _ in range(5000):
        ts = pick()
        x = sum(S.mean(random.choices(a[t], k=len(a[t]))) for t in ts); y = sum(S.mean(random.choices(b[t], k=len(b[t]))) for t in ts)
        out.append(y / x - 1)
    out.sort(); return f"{out[250]:+.1%} to {out[4750]:+.1%}"
a, b = load(sys.argv[1]), load(sys.argv[2]); both = sorted(set(a) & set(b)); random.seed(1)
print(f"{len(both)} tasks, saving {sum(S.mean(b[t]) for t in both) / sum(S.mean(a[t]) for t in both) - 1:+.1%}, 90% of the draws: same tasks {draws(lambda: both)}, other tasks {draws(lambda: random.choices(both, k=len(both)))}")
