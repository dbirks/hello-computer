# Run: python3 -I evals/offline/capped_time.py BASE[,BASE2] DESIGN[,DESIGN2] [SECONDS]
# Time saving on the tasks both sides pass, as measured and with every Mistral call counted for at most
# SECONDS (default 15). Shows whether a verdict hangs on standstills of the server.
import json, os, statistics as S, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
cap = float(sys.argv[3]) if len(sys.argv) > 3 else 15.0
def load(names):
    raw, capped, cut, calls = {}, {}, 0, 0
    for n in names.split(","):
        for r in json.load(open(R + n + "/scorecard.json"))["results"]:
            if not r["passed"]: continue
            over = [x / 1000 - cap for x in r["planner_latencies_ms"] if x / 1000 > cap]
            cut += len(over); calls += len(r["planner_latencies_ms"]); t = r["duration_ms"] / 1000
            raw.setdefault(r["scenario_id"], []).append(t); capped.setdefault(r["scenario_id"], []).append(t - sum(over))
    return raw, capped, cut, calls
a, b = load(sys.argv[1]), load(sys.argv[2]); both = sorted(set(a[0]) & set(b[0]))
for i, word in enumerate(("as measured", f"calls capped at {cap:.0f} s")):
    x, y = (sum(S.mean(s[i][t]) for t in both) for s in (a, b))
    print(f"{word:24} {x:8.0f} s against {y:8.0f} s: {y / x - 1:+.1%} on {len(both)} tasks")
print(f"calls over the limit: {a[2]} of {a[3]} against {b[2]} of {b[3]}")
