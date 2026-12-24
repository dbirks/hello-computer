# Run: python3 evals/offline/ends_and_calls.py NAME=RUN,RUN... NAME=...   (RUN is a folder in runs/local)
# For each side: passes, runs that ended with a wrong "done" (E33), and planner call times with the slowest 5% (E34).
# Runs hit by a server fault count for nobody.
import json, os, statistics as S, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
for side in sys.argv[1:]:
    name, runs = side.split("="); n = ok = wrong = 0; calls, prompt, cached = [], 0, 0
    for run in runs.split(","):
        for r in json.load(open(R + run + "/scorecard.json"))["results"]:
            if r.get("infra_error"): continue
            n += 1; ok += r["passed"]; wrong += not r["passed"] and "done" in str(r["status"]).lower()
            calls += r["planner_latencies_ms"]; prompt += r["prompt_tokens"] or 0; cached += r["cached_tokens"] or 0
    calls.sort(); slow = calls[int(len(calls) * .95):]
    print(f"{name:8} passed {ok}/{n}, wrong done {wrong}; {len(calls)} calls, median {S.median(calls) / 1000:.2f} s, slowest 5% from {slow[0] / 1000:.1f} s, mean of those {S.mean(slow) / 1000:.1f} s; {cached / max(prompt, 1):.0%} from the cache")
