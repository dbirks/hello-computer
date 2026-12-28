# F4: does the wording of the question change how well Valen finds a control, and how sure it is?
# Labelled screens from evals/grounding/data; every wording in one call per target, plus "visible?" for a control of another screen.
# Run: . scripts/env.sh; python3 -I evals/offline/valen_wording.py TARGETS
import base64, concurrent.futures as F, json, os, random, statistics as S, sys, time, urllib.request
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BASE, KEY, MODEL = os.environ["VALEN_BASE_URL"].rstrip("/"), os.environ["VALEN_API_KEY"], os.environ.get("VALEN_MODEL", "valen-decision-1-5-9b")
rows = [json.loads(l) for l in open(ROOT + "/evals/grounding/data/targets.jsonl")]
rnd = random.Random(11); sample = rnd.sample(rows, int(sys.argv[1]))
labels = {}
for r in rows: labels.setdefault(r["image"], set()).add(r["label"])
WHERE = {"now": 'Find "{}" on the screen.', "phrase": "The {}.", "control": "The {} control that can be clicked."}
SEEN = {"now": ('Is "{}" visible on the screen?', "It is clearly visible.", "It is missing or not yet visible."),
        "statement": ("The {} is visible.", None, None)}

def ask(row):
    other = rnd.choice([r["label"] for r in rows if r["app"] != row["app"] and r["label"] not in labels[row["image"]]])
    q = {f"where_{k}": {"type": "bbox", "instructions": v.format(row["label"]), "image": 0} for k, v in WHERE.items()}
    for k, (text, yes, no) in SEEN.items():
        for kind, name in (("there", row["label"]), ("absent", other)):
            q[f"{kind}_{k}"] = {"type": "noul", "instructions": text.format(name), **({"criteria": {"true": yes, "false": no}} if yes else {})}
    url = "data:image/png;base64," + base64.b64encode(open(f"{ROOT}/evals/grounding/data/{row['image']}", "rb").read()).decode()
    body = {"model": MODEL, "state": f"Step: click on \"{row['label']}\"", "images": [{"url": url}], "questions": q}
    req = urllib.request.Request(BASE + "/systemone", json.dumps(body).encode(), {"Content-Type": "application/json", "Authorization": "Bearer " + KEY})
    t = time.time(); a = json.load(urllib.request.urlopen(req, timeout=30))["answers"]
    boxes = [r["box"] for r in rows if r["image"] == row["image"] and r["label"] == row["label"]]
    inside = lambda p: any(b[0] <= p[0] <= b[2] and b[1] <= p[1] <= b[3] for b in boxes)
    pt = lambda p: (p["x"], p["y"]) if isinstance(p, dict) else p
    return time.time() - t, {k: (inside(pt(a[f"where_{k}"]["point"])), a[f"where_{k}"]["confidence"]) for k in WHERE}, {k: (a[f"there_{k}"]["noul"], a[f"absent_{k}"]["noul"]) for k in SEEN}

with F.ThreadPoolExecutor(2) as pool:
    got = list(pool.map(ask, sample))
print(f"{len(got)} targets, median {S.median(g[0] for g in got):.2f} s for {len(WHERE) + 2 * len(SEEN)} questions at once")
for k in WHERE:
    hit = [g[1][k] for g in got]; low = [h for h in hit if h[1] < .6]
    print(f"place, {k:9} hits {sum(h[0] for h in hit)}, confidence below 0.60 in {len(low)}, of those right {sum(h[0] for h in low)}")
for k in SEEN:
    print(f"seen, {k:10} there and at least 0.80: {sum(g[2][k][0] >= .8 for g in got)}, absent but at least 0.80: {sum(g[2][k][1] >= .8 for g in got)}")
