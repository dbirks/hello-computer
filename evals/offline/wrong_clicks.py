# Run: python3 evals/offline/wrong_clicks.py SOLUTIONS.json RUN...   (RUN is a folder in runs/local)
# SOLUTIONS.json: node -e "import('./evals/scenarios/late/solutions.mjs').then(m=>console.log(JSON.stringify(m.default)))"
# Counts wrong clicks (E21b): every logged action that opens, plays, saves, buys or changes something which the
# known solution of the task does not touch. Bars, popups, cookies and "load more" are neutral, and a repeat of
# a right action is not a wrong click.
import collections as C, json, os, sys
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
NEUTRAL = ("bar", "dismiss", "cookie", "load_more", "loadmore", "popup", "close")
IDS = ("id", "trackId", "playlistId", "productId", "articleId", "lineId", "key", "code")
def what(a): return (a["type"],) + tuple(str(a[k]) for k in IDS if a.get(k) is not None)
known = {t: {what(a) for a in s} for t, s in json.load(open(sys.argv[1])).items()}
for run in sys.argv[2:]:
    n, runs, tasks, kinds, missing = 0, 0, C.Counter(), C.Counter(), 0
    for r in json.load(open(ROOT + run + "/scorecard.json"))["results"]:
        if r.get("infra_error") or not r.get("run_dir"): continue
        f = f"{ROOT}{run}/{r['run_dir'].rstrip('/').split('/')[-1]}/final_state.json"
        if not os.path.exists(f): missing += 1; continue
        wrong = [what(a) for a in json.load(open(f)).get("log", []) if not any(x in a["type"].lower() for x in NEUTRAL) and what(a) not in known[r["scenario_id"]]]
        runs += 1; n += len(wrong)
        if wrong: tasks[r["scenario_id"]] += 1; kinds.update(" ".join(w) for w in wrong)
    print(f"{run}: {n} wrong clicks in {sum(tasks.values())} of {runs} runs" + (f", {missing} without a log" if missing else ""))
    print("   ", dict(tasks)); print("   ", dict(kinds.most_common(12)))
