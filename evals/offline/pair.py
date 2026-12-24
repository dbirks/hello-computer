# Run: python3 -I evals/offline/pair.py BASE[,BASE2] DESIGN[,DESIGN2] [--only task,task]
# Passes and time of a design against its base, over one or more run folders in runs/local.
import json, os, statistics as S, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
only = set(sys.argv[4].split(",")) if len(sys.argv) > 4 and sys.argv[3] == "--only" else None
def load(names):
    return [(r["scenario_id"], r["passed"], r["duration_ms"] / 1000) for n in names.split(",")
            for r in json.load(open(R + n + "/scorecard.json"))["results"] if not r.get("infra_error") and (not only or r["scenario_id"] in only)]  # a dead model server counts for nobody
def means(v): return {t: S.mean([s for u, p, s in v if u == t and p]) for t in {u for u, p, _ in v if p}}
a, b = load(sys.argv[1]), load(sys.argv[2]); x, y = means(a), means(b); both = set(x) & set(y)
print(f"passed {sum(p for _, p, _ in a)}/{len(a)} -> {sum(p for _, p, _ in b)}/{len(b)}; time on the {len(both)} tasks both pass "
      f"{S.mean([x[t] for t in both]):.1f} -> {S.mean([y[t] for t in both]):.1f} s ({S.mean([y[t] for t in both]) / S.mean([x[t] for t in both]) - 1:+.1%}); "
      f"all runs {sum(s for *_, s in b) / sum(s for *_, s in a) - 1:+.1%}")
