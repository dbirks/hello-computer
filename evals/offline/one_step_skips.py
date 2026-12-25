# Run: python3 -I evals/offline/one_step_skips.py RUN...   (names under runs/local)
# How often did a recipe pass over ONE step because its target was not on the screen, or could not be
# located, and what did it run instead? Read from Valen's recorded answers, so it also works for fitted recipes.
import collections as C, glob, json, os, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
n = C.Counter(); kinds = C.defaultdict(C.Counter); examples = C.Counter()
p = lambda a, k: a.get(k, {}).get("probability")
for name in sys.argv[1:]:
    for f in sorted(glob.glob(R + name + "/2*/trace.jsonl")):
        ev = [json.loads(line) for line in open(f)]
        o = [e for e in ev if e["event"] == "oracle_result"]
        if not o or "infrastructure" in o[0]["detail"] or "unreachable" in o[0]["detail"]: continue
        asked = {e["tick"] for e in ev if e["event"] == "planner_response"}
        far = {e["tick"] for e in ev if e["event"] == "escalation" and e["reason"].startswith("looked_ahead")}
        ran = {e["tick"]: e for e in ev if e["event"] == "action_exec"}
        ok = o[0]["passed"]; n["runs"] += 1; seen = set(); hit = False
        for e in ev:
            if e["event"] != "decider_tick" or e["tick"] in seen or "visible" not in e["answers"]: continue
            seen.add(e["tick"]); t = e["tick"]; a = e["answers"]
            if t in asked or t not in ran or t in far: continue
            n["recipe steps with a check"] += 1
            v, nv = p(a, "visible"), p(a, "next_visible")
            weak = v >= .7 and "where" in a and a["where"]["confidence"] < .6 and not (v >= .95 and a["where"]["confidence"] >= .3)
            if nv is None or nv < .7 or not (v < .7 or weak): continue
            hit = True; why = "not visible" if v < .7 else "not located"; act = ran[t]["action"]["action"]
            n["skips: " + why] += 1; kinds[act]["pass" if ok else "fail"] += 1
            examples[(name.split("-")[0], act, ran[t]["target"][:50], (ran[t]["action"].get("text") or "")[:20], "pass" if ok else "FAIL")] += 1
        if hit: n["runs with a skip"] += 1; n["runs with a skip, passed"] += ok
for k, v in n.items(): print(f"{v:6} {k}")
print("what ran instead:", {k: dict(v) for k, v in kinds.items()})
for k, v in examples.most_common(30): print(f"{v:4}", *k)
