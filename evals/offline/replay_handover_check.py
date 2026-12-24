# Run: python3 -I evals/offline/replay_handover_check.py RUN [RUN ...]
# E23 offline: replay handed back to Mistral although Valen had an idea of where the target was. Was that idea right?
# Right = Mistral then clicked the same spot (inside Valen's box, or within 0.04 of its point).
import collections as C, json, os, re, sys
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
rows = []
for n in sys.argv[1:]:
    for r in json.load(open(ROOT + n + "/scorecard.json"))["results"]:
        ev = [json.loads(l) for l in open(ROOT + n + "/" + os.path.basename(r["run_dir"].rstrip("/")) + "/trace.jsonl")]
        tick, why = None, None
        for e in ev:
            if e["event"] == "decider_tick": tick, why = e, None
            elif e["event"] == "escalation" and tick and e["tick"] == tick["tick"]: why = re.split(r"[ (]", e["reason"])[0]
            elif e["event"] == "action_exec" and tick and why and e["tick"] == tick["tick"]:
                a, A = e["action"], tick["answers"]
                for pre in ("", "next_"):
                    w = A.get(pre + "where")
                    if not w: continue
                    hit = "at" in a and a["action"] in ("click", "fill", "hover") and ((abs(a["at"]["x"] - w["point"]["x"]) < .04 and abs(a["at"]["y"] - w["point"]["y"]) < .04) or (w["bbox"]["x1"] <= a["at"]["x"] <= w["bbox"]["x2"] and w["bbox"]["y1"] <= a["at"]["y"] <= w["bbox"]["y2"]))
                    rows.append((pre or "current", why, A[pre + "visible"]["probability"], w["confidence"], A[pre + "blocker"]["probability"], hit, r["scenario_id"], e["target"][:50]))
                tick = None
print("handovers with a location:", C.Counter((r[0], r[1]) for r in rows if r[0] == "current").most_common(8))
cur = [r for r in rows if r[0] == "current"]
print("current step, handed back although Valen saw it (visible, location confidence -> Mistral clicked the same spot)")
for v in (.6, .8, .9, .95):
    for c in (.2, .3, .4, .5):
        s = [r for r in cur if r[2] >= v and c <= r[3] < .6 and r[4] < .5]
        print(f"   visible >= {v}, confidence {c} to 0.6: {sum(r[5] for r in s)} of {len(s)} right", end="")
    print()
print("the wrong ones, visible >= .8 and confidence >= .3:")
for r in cur:
    if r[2] >= .8 and .3 <= r[3] < .6 and r[4] < .5 and not r[5]: print("  ", r[1], [round(x, 2) for x in r[2:5]], r[6], "| Mistral:", r[7])
