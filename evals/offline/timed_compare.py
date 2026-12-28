"""The timed comparison: runs/local/TAG-r<round>-<arm>-<task>, one run at a time.

timed_compare.py TAG [BASE-ARM]     Passes, total time, middle task, range drawn over TASKS (not runs), steps of the recipe.
Time is compared on the tasks where both arms have at least one finished run; every run counts, failed ones too, and the
same numbers are also given for the rounds in which both arms passed.
"""
import collections, glob, json, os, random, re, statistics as S, sys

tag = sys.argv[1]; base = sys.argv[2] if len(sys.argv) > 2 else "grow"
runs = collections.defaultdict(dict); lost = []
for f in glob.glob(f"runs/local/{tag}-r*/scorecard.json"):
    m = re.match(rf"{re.escape(tag)}-r(\d+)-([a-z]+)-(.+)", f.split("/")[2])
    for r in json.load(open(f))["results"]:
        if r["infra_error"]: lost.append(f.split("/")[2]); continue
        path = f"{os.path.dirname(f)}/{os.path.basename(r['run_dir'] or '-')}/trace.jsonl"
        ev = [json.loads(l) for l in open(path)] if os.path.exists(path) else []
        asked = {e["tick"] for e in ev if e["event"] == "planner_response"}
        acts = [e for e in ev if e["event"] == "action_exec" and "wait" not in json.dumps(e["action"]).lower()[:30]]
        runs[m[2]][m[3], int(m[1])] = dict(ok=r["passed"], s=r["duration_ms"] / 1000, calls=len(asked), acts=len(acts), own=sum(e["tick"] not in asked for e in acts))
arms = sorted(runs, key=lambda a: (a != base, a)); rnd = random.Random(7)
print(f"{'arm':7} {'runs':>4} {'passed':>6} {'time':>7} {'calls':>5} {'from the recipe':>16} {'9 of 10 runs within':>20}")
for a in arms:
    v = runs[a].values(); print(f"{a:7} {len(v):4} {sum(r['ok'] for r in v):6} {sum(r['s'] for r in v):6.0f}s {sum(r['calls'] for r in v):5} {sum(r['own'] for r in v):6} of {sum(r['acts'] for r in v):<5} {sorted(r['s'] for r in v)[int(.9 * len(v))]:14.0f}s")
def compare(a, both):
    keys = [k for k in runs[a] if k in runs[base] and (not both or runs[a][k]["ok"] and runs[base][k]["ok"])]
    per = collections.defaultdict(lambda: [0, 0, 0])
    for k in keys: per[k[0]][0] += runs[a][k]["s"]; per[k[0]][1] += runs[base][k]["s"]; per[k[0]][2] += runs[a][k]["ok"] - runs[base][k]["ok"]
    t = list(per.values()); rate = lambda x: sum(v[0] for v in x) / sum(v[1] for v in x) - 1
    draws = sorted((rate(d), sum(v[2] for v in d)) for d in ([rnd.choice(t) for _ in t] for _ in range(4000))); p = sorted(d[1] for d in draws)
    print(f"{a} against {base}, {'both passed' if both else 'all runs   '}: {len(keys):3} pairs, {len(t)} tasks | time {rate(t):+.1%} (95% range {draws[100][0]:+.0%} to {draws[3900][0]:+.0%}) | middle task {S.median(v[0]/v[1]-1 for v in t):+.0%} | passes {sum(v[2] for v in t):+d} ({p[100]:+d} to {p[3900]:+d})")
for a in arms[1:]: [compare(a, b) for b in (False, True)]
if "plain" in runs and "pic" in runs: base = "plain"; compare("pic", False)
if "pic" in runs and "all" in runs: base = "pic"; compare("all", False)
tried = {os.path.basename(d) for d in glob.glob(f"runs/local/{tag}-r*") if os.path.isdir(d)}
lost += sorted(d + " (never started)" for d in tried if not os.path.exists(f"runs/local/{d}/scorecard.json"))
print("lost:", lost or "none"); print("failed:"); [print("  ", a, *k) for a in arms for k, r in sorted(runs[a].items()) if not r["ok"]]
if "-v" in sys.argv:
    for t in sorted({k[0] for a in arms for k in runs[a]}): print(f"  {t:42}", *(f"{a} {S.mean([r['s'] for k, r in runs[a].items() if k[0] == t] or [0]):5.0f}s" for a in arms))
