"""Where did the saved steps stop, was it the same place each time, and what did Mistral do next?

chain_stops.py RECIPE-FOLDER SET-PATTERN [-v]     no model calls; e.g. chain_stops.py ~/recipes 'p57-*-head'
RECIPE-FOLDER must be the one the runs really used: the first replayed step is compared with it and a mismatch is reported.
"""
import collections, glob, json, os, re, sys

LITTLE = {"the", "a", "button", "link", "in", "of", "on", "field", "icon", "for", "to", "at"}
words = lambda s: set(re.findall(r"[a-z0-9]+", s.lower())) - LITTLE
alike = lambda a, b: len(words(a) & words(b)) / max(1, len(words(a) | words(b)))
recipes = {}
for f in glob.glob(os.path.expanduser(sys.argv[1]) + "/*.json"):
    r = json.load(open(f)); recipes[os.path.basename(f)[:-5]] = r
wrong = checked = saved = done = 0
places, need, why_need = collections.defaultdict(collections.Counter), collections.Counter(), collections.defaultdict(collections.Counter)
details, none = [], 0
for folder in glob.glob(f"runs/local/{sys.argv[2]}"):
    card = json.load(open(folder + "/scorecard.json"))["results"]
    for res in card:
        r = recipes.get(res["scenario_id"]); path = f"{folder}/{os.path.basename(res['run_dir'] or '-')}/trace.jsonl"
        if not r or not os.path.exists(path):
            none += 1; continue
        run = [json.loads(l) for l in open(path)]; steps = r["steps"]; acts = []; stop = None; at = len(run)
        for i, e in enumerate(run):
            if e["event"] == "action_exec": acts.append(e["target"])
            if e["event"] == "planner_response": at = i; break
            if e["event"] == "escalation" and e["reason"] != "fit_skipped" and stop is None: stop = e["reason"]
        n = min(len(acts), len(steps)); checked += n; wrong += sum(a != s["target"] for a, s in zip(acts, steps))
        saved += len(steps); done += n; name = re.split(r" \(", stop or "Mistral had the first turn")[0]
        places[res["scenario_id"]][f"{name}, step {n} of {len(steps)}"] += 1
        if n == len(steps): continue
        later = [e["target"] for e in run[at:] if e["event"] == "action_exec"][:8]
        k = next((j for j, a in enumerate(later) if alike(a, steps[n]["target"]) >= .4), None)
        k = "not within 8" if k is None else k; need[k] += 1; why_need[name][k] += 1
        look = next((e["answers"] for e in reversed(run[:at]) if e["event"] == "decider_tick"), {})
        val = {q: round(v.get("probability", v.get("confidence", 0)), 2) for q, v in look.items()}
        details.append((name, res["scenario_id"], n, k, steps[n]["target"][:55], later[0][:55] if later else "-", val))
print(f"replayed steps that do not have the name in the recipe: {wrong} of {checked}  (must be 0, or this is the wrong folder)")
print(f"{none} runs without a recipe; saved steps {saved}, done before the first stop {done}, thrown away {saved - done}")
same = sum(max(c.values()) for c in places.values()); print(f"stopped at its most usual place: {same} of {sum(sum(c.values()) for c in places.values())} runs")
print("other actions by Mistral before it did the refused step itself:", dict(sorted(need.items(), key=str)))
for w, c in why_need.items(): print(f"   {w}: {dict(sorted(c.items(), key=str))}")
if "-v" in sys.argv:
    seen = collections.Counter()
    for d in sorted(details, key=str):
        if not seen[d[:3]]: print("  ", *d, sep=" | ")
        seen[d[:3]] += 1
