# Run: python3 -I evals/offline/replay_cost.py RUN [RUN ...]
# Where the time of replay goes: fitting call, waiting for it, last call, handovers in the middle.
import collections as C, json, os, statistics as S, sys
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
for n in sys.argv[1:]:
    k, num, total, fits, first, mid, runs = C.Counter(), C.Counter(), 0, [], [], 0, 0
    for r in json.load(open(ROOT + n + "/scorecard.json"))["results"]:
        ev = [json.loads(l) for l in open(ROOT + n + "/" + os.path.basename(r["run_dir"].rstrip("/")) + "/trace.jsonl")]
        ev = [e for e in ev if "t_ms" in e]; runs += 1; total += ev[-1]["t_ms"] - ev[0]["t_ms"]; why, ended = "start", False
        first += [e["t_ms"] for e in ev if e["event"] == "action_exec"][:1]
        for a, e in zip(ev, ev[1:]):
            if e["event"] == "escalation":
                why = e["reason"].split(" (")[0]; ended |= why in ("recipe_exhausted", "user_correction")
                if not ended and why not in ("fit_early_steps", "fit_skipped", "looked_ahead", "no_visual_change"): mid += 1
            if e["event"] != "planner_response": continue
            fit = '"usable"' in e["text"]; done = '"done"' in e["text"].split('"target"')[0]
            name = "fitting" if fit else "says done" if done else "after the end or a correction" if ended else "handover in the middle"
            if fit: fits.append(e["latency_ms"])
            k[name] += e["latency_ms"]; num[name] += 1
    print(f"{n}: {runs} runs, {total/1000:.0f} s, first action after {S.median(first)/1000:.1f} s, handovers in the middle {mid}, fitting call median {S.median(fits or [0])/1000:.1f} s")
    print("   " + "; ".join(f"{a} {b/1000:.0f} s ({b/total:.0%}, {num[a]})" for a, b in k.most_common()))
