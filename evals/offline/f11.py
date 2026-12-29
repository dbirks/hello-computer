"""The final test of the chain (DECISIONS.md section 137).

f11.py SET RECIPES     runs/local/f11s<SET>-r<round>-<arm>[x]-<task>; RECIPES holds same/, similar/ and wrong/.
Time is the whole run as the bench clocks it. "both passed" uses only the pairs in which both sides passed. The range
is drawn over tasks. An arm with an x is the repeat of a run its scorecard marked as broken; the broken one is listed.
"""
import collections, glob, json, os, random, re, sys

number, recipes = sys.argv[1:3]
WORDS = "send submit pay purchase order buy checkout delete remove discard confirm publish post subscribe unsubscribe transfer".split()
where, talks = {}, set()
for d in ("regression", "corrections", "long", "siblings2", "robust"):
    for f in glob.glob(f"evals/scenarios/{d}/*.toml"):
        t = os.path.basename(f)[:-5]; where[t] = d
        if "after_tick" in open(f).read(): talks.add(t)
def risky_targets(arm, task):
    f = f"{recipes}/{dict(same='same', sim='similar', wrong='wrong').get(arm, '-')}/{task}.json"
    return {s["target"] for s in json.load(open(f))["steps"] if s.get("risky")} if os.path.exists(f) else set()

runs, broken, unasked = collections.defaultdict(dict), [], []
for f in sorted(glob.glob(f"runs/local/f11s{number}-r*/scorecard.json")):
    name = f.split("/")[2]; round_, arm, again, task = re.match(r"f11s\d+-r(\d+)-(grow|same|sim|wrong)(x?)-(.+)", name).groups()
    text = open(f).read(); r = json.loads(text)["results"][0] if text.strip() else {"infra_error": True}
    if r["infra_error"]: broken.append(name); continue
    trace = [json.loads(l) for l in open(glob.glob(f"{os.path.dirname(f)}/*/trace.jsonl")[0])]
    asked = {e["tick"] for e in trace if e["event"] == "planner_response"}; marked = risky_targets(arm, task)
    done = [e for e in trace if e["event"] == "action_exec" and e["action"].get("action") not in ("wait",)]
    own = [e for e in done if e["tick"] not in asked]
    for e in own:
        t = str(e.get("target")); kind = e["action"].get("action")
        if t in marked or kind in ("click", "press") and set(re.findall(r"[a-z]+", t.lower())) & set(WORDS): unasked.append(f"{name}: {kind} {t}" + (" (MARKED RISKY)" if t in marked else ""))
    runs[arm][task, int(round_)] = dict(ok=r["passed"], s=r["duration_ms"] / 1000, big=len(asked), small=len(r["decider_latencies_ms"]), tokens=r["prompt_tokens"] + r["completion_tokens"], own=len(own), done=len(done), why=(r["failed_checks"] or [r["status"]])[0][:110])

rnd = random.Random(11)
def compare(title, arm, tasks, both=False):
    keys = [k for k in runs[arm] if k[0] in tasks and k in runs["grow"] and (not both or runs[arm][k]["ok"] and runs["grow"][k]["ok"])]
    if not keys: return
    per = collections.defaultdict(lambda: [0, 0])
    for k in keys: per[k[0]][0] += runs[arm][k]["s"]; per[k[0]][1] += runs["grow"][k]["s"]
    t = list(per.values()); rate = lambda x: sum(v[0] for v in x) / sum(v[1] for v in x) - 1
    draws = sorted(rate([rnd.choice(t) for _ in t]) for _ in range(4000)); mid = sorted(a / b - 1 for a, b in t)[len(t) // 2]
    side = lambda a: [runs[a][k] for k in keys]; p90 = lambda a: sorted(r["s"] for r in side(a))[int(.9 * len(keys))]; total = lambda a, x: sum(r[x] for r in side(a))
    print(f"{title:34} {len(t):2} tasks {len(keys):3} pairs | passed {total('grow', 'ok'):3} -> {total(arm, 'ok'):3} | {total('grow', 's'):5.0f}s -> {total(arm, 's'):5.0f}s {rate(t):+6.1%} ({draws[100]:+.0%} to {draws[3900]:+.0%}), middle task {mid:+.0%}"
          + ("" if both else f" | 9 of 10 within {p90('grow'):.0f}s -> {p90(arm):.0f}s | big model {total('grow', 'big')} -> {total(arm, 'big')} calls, tokens {total('grow', 'tokens') / 1e6:.1f} -> {total(arm, 'tokens') / 1e6:.1f} M | small model {total(arm, 'small')} calls | from the recipe {total(arm, 'own')} of {total(arm, 'done')}"))
known = {t for t, d in where.items() if d in ("regression", "corrections", "long")}; changed = {t for t, d in where.items() if d == "robust"}; fresh = {t for t, d in where.items() if d == "siblings2"}
for title, arm, tasks in (("A known tasks", "same", known), ("B changed pages", "same", changed), ("E fresh tasks, own recipe", "same", fresh), ("C fresh tasks, similar recipe", "sim", fresh), ("D wrong recipe", "wrong", known),
                          ("A and B, user changes their mind", "same", (known | changed) & talks), ("A without the long tasks", "same", {t for t in known if where[t] != "long"})):
    compare(title, arm, tasks); compare("   both passed", arm, tasks, True)
started = {re.sub(r"-(grow|same|sim|wrong)x-", r"-\1-", os.path.basename(d)) for d in glob.glob(f"runs/local/f11s{number}-r*") if os.path.isdir(d)}
have = {f"f11s{number}-r{k[1]}-{a}-{k[0]}" for a in runs for k in runs[a]}
print("broken runs with a scorecard:", broken or "none"); print("still missing:", sorted(started - have) or "none")
print("risky-looking steps carried out without the big model:", len(unasked)); [print("  ", x) for x in unasked]
print("failed:"); [print("  ", arm, *k, "|", r["why"]) for arm in ("grow", "same", "sim", "wrong") for k, r in sorted(runs[arm].items()) if not r["ok"]]
