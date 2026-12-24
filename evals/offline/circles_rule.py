# Run: uv run --no-project --with pillow --with numpy python evals/offline/circles_rule.py
# E12 offline: in recorded runs that still have screenshots, when would "third identical action from the
# same screen" have fired, and did those runs pass? Same measure as crates/core-engine/src/circles.rs.
import collections as C, glob, json, os
import numpy as np
from PIL import Image
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
def grey(f): return np.asarray(Image.open(f).convert("RGB")).astype(np.float32) @ np.array([.299, .587, .114], np.float32)
def same(a, b):
    if a.shape != b.shape: return False
    ys, xs = np.nonzero(np.abs(a - b) > 40)
    if len(ys) == 0: return True
    if len(ys) > 4000: return False
    for wy in {(y // 8 - d) * 8 for y in ys for d in range(3)}:
        r = (ys >= wy) & (ys < wy + 24)
        for wx in {(x // 8 - d) * 8 for x in xs[r] for d in range(2)}:
            m = r & (xs >= wx) & (xs < wx + 16)
            if len(set(xs[m])) >= 4 and len(set(ys[m])) >= 4: return False
    return True
def alike(p, q):
    (a, t), (b, u) = p, q
    if a["action"] != b["action"] or a.get("text") != b.get("text") or a.get("combo") != b.get("combo") or a.get("button") != b.get("button") or a.get("count") != b.get("count"): return False
    if a["action"] == "scroll" and (a["dy"] > 0) != (b["dy"] > 0): return False
    if "at" in a and "at" in b and abs(a["at"]["x"] - b["at"]["x"]) + abs(a["at"]["y"] - b["at"]["y"]) < .02: return True
    return t == u
seen, fired = C.Counter(), []
for p in sorted(glob.glob(ROOT + "*/*/trace.jsonl")):
    if any(x in p for x in ("hold", "unseen")): continue
    d = os.path.dirname(p) + "/frames/"
    if not os.path.isdir(d): continue
    try: ev = [json.loads(l) for l in open(p)]
    except ValueError: continue
    res = next((e for e in ev if e["event"] == "oracle_result"), None)
    if not res: continue
    acts, shots, hit = [], {}, None
    for e in ev:
        if e["event"] == "user_update": acts = []
        if e["event"] != "action_exec" or e["action"]["action"] == "wait": continue
        k, t = (e["action"], e["target"]), e["tick"]; f = d + f"tick_{t:03}_raw.png"
        if not os.path.exists(f): continue
        old = [u for a, u in acts if alike(a, k)]
        if len(old) >= 2:
            g = lambda u: shots.setdefault(u, grey(d + f"tick_{u:03}_raw.png"))
            if sum(same(g(u), g(t)) for u in old) >= 2 and not hit: hit = (t, k[1])
        acts.append((k, t))
    seen[res["passed"]] += 1
    if hit: fired.append((res["passed"], p[len(ROOT):-12], hit, max(e.get("tick") or 0 for e in ev)))
print("runs with screenshots:", dict(seen), "| would have fired in:", C.Counter(x[0] for x in fired))
for x in fired: print("  ", "passed" if x[0] else "failed", x[1], "at turn", x[2][0], "of", x[3], "|", x[2][1])
