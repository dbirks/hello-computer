# Run: python3 -I evals/offline/drop_bad_recipes.py BASE[,BASE2] DESIGN[,DESIGN2]
# E56, worked out from recorded runs: BASE ran without recipes, DESIGN with them. The runs of a task are taken in
# order. After a DESIGN run that did not end with "done", or left its recipe 6 times or more, the recipe is gone: from
# then on the BASE run with the same number counts for this task, also in the sets named after it, so name them in the
# order they ran. Lost runs are skipped on both sides.
# A task without a recipe (no recipe step ran) counts as it is.
import collections as C, json, os, statistics as S, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
LIMIT = 6
OWN = {"fit_skipped", "fit_early_steps", "recipe_exhausted", "user_correction", "no_visual_change", "moved_before_click", "action_changed_nothing"}
def load(name):
    t = C.defaultdict(list)
    for r in json.load(open(R + name + "/scorecard.json"))["results"]: t[r["scenario_id"]].append(r)
    return {k: sorted(v, key=lambda r: r["repeat"]) for k, v in t.items()}
def left(name, r):
    n, had = 0, False
    if not r["run_dir"]: return 0, False
    f = R + name + "/" + os.path.basename(r["run_dir"]) + "/trace.jsonl"
    for line in open(f):
        e = json.loads(line)
        if e["event"] != "escalation": continue
        why = e["reason"].split(" (")[0]
        if why.startswith("fit_"): had = True
        if why == "recipe_exhausted": break
        n += why not in OWN and not why.startswith("recipient_look")
    return n, had
count = C.Counter(); time = {"base": C.defaultdict(list), "design": C.defaultdict(list), "rule": C.defaultdict(list)}; gone = []; thrown = set()
for bn, dn in zip(sys.argv[1].split(","), sys.argv[2].split(",")):
    b, d = load(bn), load(dn)
    for task in d:
        for i, r in enumerate(d[task]):
            other = b[task][i] if i < len(b.get(task, [])) else None
            use = other if task in thrown else r
            for side, x in (("base", other), ("design", r), ("rule", use)):
                if x is None or x["infra_error"]: count[side + " lost"] += 1; continue
                count[side + " runs"] += 1; count[side] += x["passed"]
                if x["passed"]: time[side][dn + task].append(x["duration_ms"] / 1000)
            if task not in thrown and not r["infra_error"]:
                n, had = left(dn, r)
                if had and (r["status"] != "done" or n >= LIMIT): thrown.add(task); gone.append(f"{dn.split('-')[1]} {task} after run {i + 1} ({r['status']}, left {n} times, {'passed' if r['passed'] else 'failed'})")
for s, w in (("base", "without recipes"), ("design", "with recipes"), ("rule", "with recipes, bad ones thrown away")):
    print(f"{w:38} {count[s]} of {count[s + ' runs']}, lost {count[s + ' lost']}")
for s in ("design", "rule"):
    both = [t for t in time["base"] if t in time[s]]; x = sum(S.mean(time["base"][t]) for t in both); y = sum(S.mean(time[s][t]) for t in both)
    print(f"time, {s:7} against without recipes: {y / x - 1:+.1%} on {len(both)} tasks")
print("recipes thrown away:", len(gone)); print("\n".join("  " + g for g in gone))
