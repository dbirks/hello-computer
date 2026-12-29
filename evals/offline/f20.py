"""What cleaning a recipe would save (DECISIONS.md section 143). f20.py: reads runs/local/f11s* and f11-recipes-*."""
import collections, glob, json, os, re

HOME = os.path.expanduser("~/.cache/hello-computer/f11-recipes-")
kind = lambda s: s["action"]["kind"]
def detours(steps):
    """(first, last) index of every detour."""
    out, i = [], 0
    while i < len(steps):
        k, last = kind(steps[i]), None
        n = steps[i + 1] if i + 1 < len(steps) else None
        if k == "right_click":
            last = i + 1 if n and (kind(n) == "key" or re.search("dismiss|outside|empty|blank", n["target"].lower())) else i
        elif n and {k, kind(n)} == {"scroll_up", "scroll_down"}: last = i + 1
        elif n and k == kind(n) and steps[i]["target"] == n["target"] and k in ("click", "hover"): last = i
        if last is None: i += 1
        else: out.append((i, last)); i = last + 1
    return out

runs, recipes = collections.defaultdict(list), {}
total = lost = 0; found = collections.Counter(); per = collections.Counter(); unmatched = 0
for f in sorted(glob.glob("runs/local/f11s[1-4]-r*-same*/scorecard.json")):
    n, r, task = re.match(r"f11s(\d)-r(\d)-samex?-(.+)", f.split("/")[2]).groups()
    if not open(f).read().strip(): continue
    res = json.load(open(f))["results"][0]
    if res["infra_error"]: continue
    path = f"{HOME}{n}/same/{task}.json"
    if not os.path.exists(path): continue
    steps = json.load(open(path))["steps"]; recipes[n, task] = len(steps)
    runs[n, task].append(res["duration_ms"] / 1000); total += res["duration_ms"] / 1000
    ds = detours(steps)
    if not ds: continue
    acts = [e for e in map(json.loads, open(glob.glob(f"{os.path.dirname(f)}/*/trace.jsonl")[0])) if e["event"] == "action_exec"]
    pos = 0
    for a, b in ds:
        at = next((i for i in range(pos, len(acts)) if acts[i].get("target") == steps[a]["target"]), None)
        if at is None: unmatched += 1; continue
        after = steps[b + 1]["target"] if b + 1 < len(steps) else None
        to = next((i for i in range(at + b - a + 1, len(acts)) if after and acts[i].get("target") == after), None)
        if to is None: unmatched += 1; continue
        # Without the detour the step before would lead straight to the step after: one ordinary step (0.6 s) stays.
        s = max(0, (acts[to]["t_ms"] - acts[at - 1]["t_ms"] if at else acts[to]["t_ms"]) / 1000 - .6)
        lost += s; found[kind(steps[a])] += 1; per[task] += s; pos = at
print(f"a) {len(runs)} recipes used, {sum(map(len, runs.values()))} chain runs, {total:.0f} s; detours met {sum(found.values())} {dict(found)}, not matched {unmatched}; {lost:.0f} s = {lost / total:.1%}")
print("   most:", [(t, round(s)) for t, s in per.most_common(6)])
for x, y in ("12", "34"):
    short = mean = longer = 0; tasks = same = 0
    for (n, t), v in runs.items():
        if n != x or (y, t) not in runs: continue
        p, q = sum(v) / len(v), sum(runs[y, t]) / len(runs[y, t]); a, b = recipes[x, t], recipes[y, t]; tasks += 1; same += a == b
        mean += (p + q) / 2; short += (p + q) / 2 if a == b else p if a < b else q; longer += min(p, q)
    print(f"b) sets {x}+{y}: {tasks} tasks, {same} with equal length; mean {mean:.0f} s, fewer steps {short:.0f} s ({short / mean - 1:+.1%}); best possible choice afterwards {longer:.0f} s ({longer / mean - 1:+.1%})")
