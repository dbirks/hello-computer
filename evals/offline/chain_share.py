"""How much of the work did the saved steps do, and why did they stop?

chain_share.py SET [SET ...]     no model calls. Reads runs/local/SET/*/trace.jsonl of runs with the policy "replay".
An action belongs to the recipe when no answer of the planner came in the same turn. Waits do not count as actions.
"""
import collections, glob, json, os, re, statistics as S, sys

total = collections.Counter(); reasons = collections.Counter(); ends = collections.Counter(); per = []; look = collections.Counter()
for name in sys.argv[1:]:
    for r in json.load(open(f"runs/local/{name}/scorecard.json"))["results"]:
        path = f"runs/local/{name}/{os.path.basename(r['run_dir'] or '-')}/trace.jsonl"
        if r["infra_error"] or not os.path.exists(path):
            total["lost"] += 1; continue
        run = [json.loads(l) for l in open(path)]; asked = {e["tick"] for e in run if e["event"] == "planner_response"}
        acts = [e for e in run if e["event"] == "action_exec" and "wait" not in json.dumps(e["action"]).lower()[:30]]
        mine = sum(e["tick"] not in asked for e in acts); has = any(e["event"] == "decider_tick" for e in run)
        why = [e["reason"] for e in run if e["event"] == "escalation"]
        for w in why:
            w = re.sub(r" ?\([0-9.]+\)", "", w)
            if w.startswith("pause: "): reasons[w[7:]] += 1
            elif w.startswith("second_look"): look["second looks"] += 1
            elif w.startswith("ready_early"): ends["ready_early"] += 1
            elif w not in ("fit_skipped",): ends[w] += 1
        total["runs"] += 1; total["passed"] += r["passed"]; total["actions"] += len(acts); total["recipe"] += mine; total["calls"] += len([e for e in run if e["event"] == "planner_response"])
        per.append((mine / max(1, len(acts)), r["scenario_id"], mine, len(acts), len(asked), r["passed"], round(r["duration_ms"] / 1000)))
look["then the planner"] = sum(v for k, v in reasons.items() if k not in ("risky_step", "typing_at_cursor", "step_without_target", "action_changed_nothing"))
print(f"{total['runs']} runs, {total['passed']} passed, {total['lost']} lost; {total['actions']} actions, {total['recipe']} from the recipe ({total['recipe']/max(1,total['actions']):.0%}), {total['calls']} calls to the planner")
print("pauses:", dict(reasons.most_common())); print("ended or other:", dict(ends.most_common())); print(dict(look))
for p in sorted(per): print(f"   {p[0]:4.0%} {p[1]:42} {p[2]:3} of {p[3]:3} actions, {p[4]:3} planner turns, {'passed' if p[5] else 'FAILED'}, {p[6]} s")
