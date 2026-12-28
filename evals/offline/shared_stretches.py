"""F9: how much of a task could be done with stretches saved from OTHER tasks? No model calls.

shared_stretches.py RECIPE-FOLDER [MIN-LENGTH]
Two steps are the same kind of step when the action is the same and the names share at least half the words of the shorter one once everything a user would fill in
is taken out: capitalised words after the first one, numbers, quoted text, and words of the goal. A task and its own
variants (siblings, changed pages) do not count as "other". Every step is covered at most once, longest stretches first.
"""
import collections, glob, json, os, re, sys

least = int(sys.argv[2]) if len(sys.argv) > 2 else 3
LITTLE = {"the", "a", "in", "of", "on", "for", "to", "at", "button", "link", "field", "icon", "row", "result", "search", "s"}
def kind(step, goal):
    name = re.sub(r"[“\"'‘].*?[”\"'’]", " ", step["target"]); out = []
    for i, w in enumerate(re.findall(r"[A-Za-z0-9]+", name)):
        if (i and w[0].isupper()) or w[0].isdigit() or w.lower() in goal or w.lower() in LITTLE: continue
        out.append(w.lower())
    return step["action"]["kind"], tuple(sorted(set(out)))
tasks = {}
for f in sorted(glob.glob(sys.argv[1] + "/*.json")):
    r = json.load(open(f)); goal = set(re.findall(r"[a-z0-9]+", r["goal"].lower())) - {"cart", "menu", "queue", "playlist", "comment", "save", "like", "reply", "archive"}
    tasks[os.path.basename(f)[:-5]] = [kind(s, goal) for s in r["steps"]]
app = lambda t: next(w for w in t.split("-") if w in ("mail", "music", "news", "shop", "desktop"))
total = covered = turns = 0; used = collections.Counter()
for t, steps in tasks.items():
    others = [s for o, s in tasks.items() if o != t and app(o) == app(t) and o.split("-sib")[0] != t.split("-sib")[0]]
    def same(a, b):
        x, y = set(a[1]), set(b[1])
        return a[0] == b[0] and (x == y or bool(x & y) and len(x & y) / min(len(x), len(y)) >= .5)
    def longest(i):
        best = 0
        for s in others:
            for j in range(len(s)):
                n = 0
                while i + n < len(steps) and j + n < len(s) and same(steps[i + n], s[j + n]): n += 1
                best = max(best, n)
        return best
    i = c = calls = 0
    while i < len(steps):
        n = longest(i); n = n if n >= least and any(k[1] for k in steps[i:i + n]) else 0
        if n: used[" > ".join(f"{k[0]} {' '.join(k[1]) or '…'}" for k in steps[i:i + n])] += 1; c += n; calls += 1; i += n
        else: i += 1
    total += len(steps); covered += c; turns += len(steps) - c + calls
    print(f"{t:42} {c:3} of {len(steps):3} steps, {calls} calls")
print(f"\nstretches of at least {least}: {covered} of {total} steps ({covered/total:.0%}); Mistral turns {total} -> {turns} ({turns/total-1:+.0%})")
for k, v in used.most_common(12): print("  ", v, "x", k[:150])
