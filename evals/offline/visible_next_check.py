# Run: uv run --no-project --with pillow --with numpy python evals/offline/visible_next_check.py RUN [RUN ...]
# E24 offline: how often was the next target already on the screen, in the same place, when the step before was decided?
# Those calls to Mistral could be saved if it named both steps at once. Passed runs of `direct` only.
import collections as C, glob, json, os, statistics as S, sys
import numpy as np
from PIL import Image
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
def grey(f): return np.asarray(Image.open(f).convert("L")).astype(np.int16)
def spot(a, x, y, r=(.05, .03)):
    h, w = a.shape; return a[max(0, int((y - r[1]) * h)):int((y + r[1]) * h) + 1, max(0, int((x - r[0]) * w)):int((x + r[0]) * w) + 1]
tot, ok, kinds, chain, saved = 0, 0, C.Counter(), C.Counter(), C.defaultdict(lambda: [0, 0])
for n in sys.argv[1:]:
    for p in sorted(glob.glob(ROOT + n + "/*/trace.jsonl")):
        ev = [json.loads(l) for l in open(p)]
        if not any(e["event"] == "oracle_result" and e["passed"] for e in ev): continue
        goal = next(e["goal"] for e in ev if e["event"] == "run_started"); d = os.path.dirname(p) + "/frames/tick_"
        a = [(e["tick"], e["action"], e["target"]) for e in ev if e["event"] == "action_exec"]; run = 0
        for (t0, a0, _), (t1, a1, g1) in zip(a, a[1:]):
            tot += 1; saved[goal][1] += 1; f0, f1 = f"{d}{t0:03}_raw.png", f"{d}{t1:03}_raw.png"
            if "at" not in a1 or not (os.path.exists(f0) and os.path.exists(f1)): run = 0; continue
            if a0["action"] == "scroll": run = 0; continue
            s0, s1 = spot(grey(f0), a1["at"]["x"], a1["at"]["y"]), spot(grey(f1), a1["at"]["x"], a1["at"]["y"])
            same = (np.abs(s0 - s1) > 30).mean() < .01 and s0.std() > 3  # the same picture there, and not an empty area
            if same: ok += 1; run += 1; kinds[a0["action"] + " then " + a1["action"]] += 1; saved[goal][0] += 1
            else: chain[run] += run > 0; run = 0
        chain[run] += run > 0
print(f"steps after the first: {tot}; target already there and unchanged: {ok} ({ok/tot:.0%})"); print("kinds", kinds.most_common(8)); print("lengths of such rows", sorted(chain.items()))
for g, (k, m) in sorted(saved.items(), key=lambda x: -x[1][0] / x[1][1]): print(f"   {k:3}/{m:3}  {g[:80]}")
