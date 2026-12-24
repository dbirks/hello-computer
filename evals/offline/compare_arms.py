# Run: python3 -I evals/offline/compare_arms.py NAME=run[,run...] NAME=run[,run...] ...   (first NAME is the baseline)
# Reads runs/local/<run>/scorecard.json and the traces next to it. Everything but pass/fail comes from the traces.
import collections as C, json, os, statistics as S, sys
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
def load(names):
    out = []
    for n in names.split(","):
        for r in json.load(open(ROOT + n + "/scorecard.json"))["results"]:
            if r.get("infra_error"): continue  # a dead model server counts for nobody
            x = dict(task=r["scenario_id"], ok=r["passed"], status=r["status"], secs=r["duration_ms"] / 1000, calls=[], valen=[], steps=C.Counter(), why=C.Counter(), run=n + "/" + os.path.basename(r.get("run_dir") or "?"))
            src, acts = {}, []  # who decided a tick: the last model that answered before the action
            try:
                for l in open(ROOT + x["run"] + "/trace.jsonl"):
                    e = json.loads(l); k = e["event"]; t = e.get("tick")
                    if k == "planner_response":
                        u = e.get("usage") or {}; x["calls"].append((t, e["latency_ms"], u.get("prompt_tokens") or 0, u.get("cached_tokens") or 0)); src[t] = "Mistral"
                    elif k == "decider_tick": x["valen"].append(e["latency_ms"]); src[t] = "Valen"
                    elif k == "action_exec": acts.append((t, src.get(t)))
                    elif k == "escalation": x["why"][e["reason"].split(" (")[0][:48]] += 1; src.pop(t, None)
                # An action can start while Mistral is still writing: then the answer is logged after it.
                for t, who in acts: x["steps"][who or src.get(t, "code")] += 1
            except OSError: x["why"]["no trace"] += 1
            out.append(x)
    return out
A = {a.split("=")[0]: load(a.split("=")[1]) for a in sys.argv[1:]}; base = next(iter(A)); mean = lambda v: S.mean(v) if v else float("nan")
def secs(R): return {t: mean([x["secs"] for x in R if x["task"] == t and x["ok"]]) for t in {x["task"] for x in R if x["ok"]}}
for n, R in A.items():
    k = len(R); calls = [c for x in R for c in x["calls"]]; v = [m for x in R for m in x["valen"]]; st = sum((x["steps"] for x in R), C.Counter()); tot = sum(st.values()) or 1
    late = [c[1] for c in calls if c[0] and c[0] >= 6]
    print(f"== {n}: passed {sum(x['ok'] for x in R)}/{k}, median {S.median(x['secs'] for x in R):.0f} s, all {sum(x['secs'] for x in R):.0f} s")
    print(f"   Mistral {len(calls)/k:.1f} calls a run, median {S.median([c[1] for c in calls] or [0])/1000:.2f} s (turn 6+: {S.median(late or [0])/1000:.2f} s), cached {sum(c[3] for c in calls)/max(1, sum(c[2] for c in calls)):.0%}; Valen {len(v)/k:.1f} calls, median {S.median(v or [0])/1000:.2f} s")
    print("   steps decided by", ", ".join(f"{a} {b/tot:.0%}" for a, b in st.most_common()), "| back to Mistral:", dict(sum((x["why"] for x in R), C.Counter()).most_common(9)))
    if n != base:
        a, b = secs(A[base]), secs(R); both = sorted(set(a) & set(b))
        if both: print(f"   time on the {len(both)} tasks both pass: {base} {mean([a[t] for t in both]):.1f} s, {n} {mean([b[t] for t in both]):.1f} s ({mean([b[t] for t in both])/mean([a[t] for t in both])-1:+.0%}), faster on {sum(b[t] < a[t] for t in both)}")
print("\nper task: passed/runs and mean seconds of all runs"); print(" " * 40 + "".join(f"{n:>16}" for n in A))
for t in sorted({x["task"] for R in A.values() for x in R}):
    print(f"{t:40}" + "".join(f"{sum(x['ok'] for x in R if x['task'] == t):>6}/{sum(x['task'] == t for x in R)} {mean([x['secs'] for x in R if x['task'] == t]):6.1f}s" for R in A.values()))
print("\nfailed runs"); [print("  ", n, x["run"], x["status"], round(x["secs"]), "s") for n, R in A.items() for x in R if not x["ok"]]
