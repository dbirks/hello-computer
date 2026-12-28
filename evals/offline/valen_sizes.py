# F7: does a smaller Valen find our buttons as well as the 9B, and how much time could it save?
# Labelled pages of our own test sites. The small sizes only exist on the makers' free service, so their time includes the way there.
# Run: . scripts/env.sh; python3 -I evals/offline/valen_sizes.py TARGETS
import base64, concurrent.futures as F, json, os, random, statistics as S, sys, time, urllib.error, urllib.request
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
FREE = "https://api.valen-team.workers.dev/v1/systemone"
rows = [json.loads(l) for l in open(ROOT + "/evals/grounding/data/targets.jsonl")]
rnd = random.Random(5); sample = rnd.sample(rows, int(sys.argv[1])); absent = {}
for i, r in enumerate(sample):
    here = {x["label"] for x in rows if x["image"] == r["image"]}
    absent[i] = rnd.choice([x["label"] for x in rows if x["app"] != r["app"] and x["label"] not in here])

def ask(size, i, row):
    data = base64.b64encode(open(f"{ROOT}/evals/grounding/data/{row['image']}", "rb").read()).decode()
    seen = lambda n: {"type": "noul", "instructions": f'Is "{n}" visible on the screen?', "criteria": {"true": "It is clearly visible.", "false": "It is missing or not yet visible."}}
    q = {"where": {"type": "bbox", "instructions": f'Find "{row["label"]}" on the screen.', "image": 0}, "there": seen(row["label"]), "absent": seen(absent[i])}
    head = {"Content-Type": "application/json", "User-Agent": "grounding-test/1.0", "TypeSafe-Danger-Zone-Images": "true"}
    if size == "9b":
        url = os.environ["VALEN_BASE_URL"].rstrip("/") + "/systemone"; head["Authorization"] = "Bearer " + os.environ["VALEN_API_KEY"]
        body = {"model": "valen-decision-1-5-9b", "state": "A web page.", "images": [{"url": "data:image/png;base64," + data}], "questions": q}
    else:
        url = FREE; body = {"model": "valen-" + size, "state": "A web page.\npage-picture-1", "assets": {"page-picture-1": {"type": "image", "format": "png", "data_base64": data}}, "questions": q}
    for wait in (3, 8, 0):
        t = time.time()
        try:
            r = json.load(urllib.request.urlopen(urllib.request.Request(url, json.dumps(body).encode(), head), timeout=30)); break
        except urllib.error.HTTPError as e:
            text = e.read()[:160].decode(errors="replace")
            if e.code != 429 or not wait: return f"HTTP {e.code} {text}"
            time.sleep(wait)
        except (urllib.error.URLError, TimeoutError) as e:
            return str(e)[:100]
    took = time.time() - t; a = r["answers"]; p = a["where"]["point"]; p = (p["x"], p["y"]) if isinstance(p, dict) else p
    boxes = [x["box"] for x in rows if x["image"] == row["image"] and x["label"] == row["label"]]
    return took, any(b[0] <= p[0] <= b[2] and b[1] <= p[1] <= b[3] for b in boxes), a["there"]["noul"] >= .8, a["absent"]["noul"] >= .8, r.get("timing")

def arm(size):
    got = [ask(size, i, r) for i, r in enumerate(sample)]; ok = [g for g in got if not isinstance(g, str)]
    bad = [g for g in got if isinstance(g, str)]
    if not ok: return f"{size}: no answers, {bad[0]}"
    return (f"{size:5}{len(ok)} answers, median {S.median(g[0] for g in ok):.2f} s, hits {sum(g[1] for g in ok)}, sees what is there {sum(g[2] for g in ok)}, "
            f"sees what is not there {sum(g[3] for g in ok)}, server says {ok[-1][4]}" + (f", {len(bad)} errors: {bad[0]}" if bad else ""))

with F.ThreadPoolExecutor(4) as pool:
    for line in pool.map(arm, ("0.8b", "2b", "4b", "9b")): print(line, flush=True)
