"""F16: are Valen's "not visible" and "not sure where" right? From recorded runs only, no model calls.
doubts.py [-v] RUN-GLOB ...
A doubt = the recipe paused because of Valen and Mistral took the turn. NEEDLESS when Mistral then acted inside Valen's
box, or did an action on a target with the same words whose place is within 0.05 of it. RIGHT when Mistral did
something else. For comparison: the steps Valen let pass and the run went on without a pause."""
import collections, glob, json, re, sys
LITTLE = {"the", "a", "in", "of", "on", "for", "to", "at", "button", "link", "field", "icon", "row", "result", "email", "option", "s"}
words = lambda t: set(re.findall(r"[a-z0-9]+", t.lower())) - LITTLE
rows = []
for pattern in [a for a in sys.argv[1:] if a[0] != "-"]:
    for f in glob.glob(pattern + "/*/trace.jsonl"):
        ev = [json.loads(l) for l in open(f)]; act = {e["tick"]: e for e in ev if e["event"] == "action_exec"}
        ask = {e["tick"]: e["answers"] for e in ev if e["event"] == "decider_tick" and "where" in e.get("answers", {})}
        why = {e["tick"]: e["reason"] for e in ev if e["event"] == "escalation" and e["reason"].startswith("pause: ")}
        for t, a in ask.items():
            w = a["where"]; box = w.get("bbox")
            if t not in act or not box: continue
            e = act[t]; at = e["action"].get("at"); v, c, b = a["visible"]["probability"], w["confidence"], a["blocker"]["probability"]
            if t in why and why[t].split()[1] in ("target_not_visible", "low_location_confidence", "blocker"):
                inside = bool(at) and box["x1"] - .01 <= at["x"] <= box["x2"] + .01 and box["y1"] - .01 <= at["y"] <= box["y2"] + .01
                # What the recipe wanted stands in the wait of the second look, one tick earlier.
                want = act.get(t - 1, {}).get("target", "") if act.get(t - 1, {}).get("action", {}).get("action") == "wait" else ""
                rows.append(("needless" if inside and (not want or words(want) & words(e["target"])) else "right", why[t].split()[1], v, c, b, want or "?", e["target"], f.split("/")[2]))
            elif e["action"]["action"] != "wait" and t not in why: rows.append(("passed", "", v, c, b, e["target"], e["target"], f.split("/")[2]))
n = collections.Counter((r[0], r[1]) for r in rows); print(dict(n))
if "-v" in sys.argv:
    for r in sorted(r for r in rows if r[0] != "passed"): print(f"{r[0]:9}{r[1][:20]:21} visible {r[2]:.2f} sure {r[3]:.2f} blocker {r[4]:.2f} | wanted {r[5][:42]:42} | Mistral did {r[6][:42]:42} | {r[7][:44]}")
print("\nrule: let pass when sure >= C and visible >= V            needless doubts saved | right doubts lost")
D = [r for r in rows if r[0] != "passed" and r[1] != "blocker"]
for C in (.5, .6, .7, .8):
    print(f"  C {C}: " + "  ".join(f"V {V}: {sum(r[0] == 'needless' and r[3] >= C and r[2] >= V for r in D):3} of {sum(r[0] == 'needless' for r in D)} | {sum(r[0] == 'right' and r[3] >= C and r[2] >= V for r in D):2} of {sum(r[0] == 'right' for r in D)}" for V in (0, .1, .2, .3)))
