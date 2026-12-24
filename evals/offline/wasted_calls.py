# Run: python3 evals/offline/wasted_calls.py RUN...   (RUN is a folder in runs/local)
# Counts planner calls that a better step would have saved (E37). No model is asked.
# "First click": a click on a text field, and the very next action types into the same field.
import collections as C, glob, json, os, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
calls, total, n, ms = 0, 0, C.Counter(), C.Counter()
for f in [f for a in sys.argv[1:] for f in glob.glob(R + a + "/2026*/trace.jsonl")]:
    ev = [json.loads(l) for l in open(f)]
    acts = [e for e in ev if e["event"] == "action_exec"]
    lat = {e["tick"]: e.get("latency_ms", 0) for e in ev if e["event"] == "planner_response"}
    calls += len(lat); total += sum(lat.values())
    def count(kind, e): n[kind] += 1; ms[kind] += lat.get(e["tick"], 0)
    for p, q in zip(acts, acts[1:]):
        x, y = p["action"], q["action"]
        types = y["action"] in ("fill", "type")
        if x["action"] == "click" and types:
            a, b = x["at"], y.get("at")
            if b is None or abs(a["x"] - b["x"]) < .05 and abs(a["y"] - b["y"]) < .05: count("first click", p)
        if x["action"] == y["action"] == "scroll": count("scroll after scroll", q)
        if x["action"] == y["action"] == "fill": count("type, then type elsewhere", q)
        if x["action"] == "wait": count("wait", p)
print(f"{calls} planner calls, {total / 1000:.0f} s")
for k, c in n.most_common(): print(f"  {k:26} {c:4} = {c / calls:.1%} of calls, {ms[k] / total:.1%} of the time")
