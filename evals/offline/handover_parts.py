"""F13: after a recipe hands over at a change of mind, does Mistral forget parts of the goal? Can words or notes help?
Run: . scripts/env.sh; python3 -I evals/offline/handover_parts.py [REPEATS]
Takes the recorded failed runs of news-read-most-read-save-first (goal: read three stories, save one). Sends the recorded
request again and walks on through the recorded screens as long as the model does the same as in the failed run.
Bad: it says "done" with one of three stories read. Good: it leaves the recorded path for the list or another story."""
import base64, glob, json, os, re, subprocess, sys, urllib.request
from concurrent.futures import ThreadPoolExecutor
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
URL, KEY = os.environ["PLANNER_BASE_URL"].rstrip("/"), os.environ["PLANNER_API_KEY"]
N = int(sys.argv[1]) if len(sys.argv) > 1 else 8
PARTS = ' Then go through the user\'s goal part by part: in "progress", write which parts these steps have done and which parts are still open.'
NOTES = {'click "Ostreli night market': " Reading Most Read story 1.", 'click "Browser Back button"': " Finished reading Most Read story 1; return to the list and open story 2."}
src = subprocess.run(["git", "show", "exp/r3-chain:crates/core-engine/src/direct.rs"], cwd=ROOT, capture_output=True, text=True, check=True).stdout
SCHEMA = json.loads(re.sub(r",(\s*[}\]])", r"\1", re.search(r"fn next_action_schema\(\) -> Value \{\s*json!\((\{.*?\n    \})\)", src, re.S).group(1)))
def picture(path):
    jpg = subprocess.run(["magick", path, "-quality", "90", "jpg:-"], capture_output=True, check=True).stdout
    return {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + base64.b64encode(jpg).decode()}}
def ask(messages):
    body = {"model": "mistral-5-nano-95b-a7b", "max_tokens": 1500, "reasoning_effort": "low", "messages": messages,
            "response_format": {"type": "json_schema", "json_schema": {"name": "next_action", "strict": True, "schema": SCHEMA}}}
    q = urllib.request.Request(URL + "/chat/completions", json.dumps(body).encode(), {"Authorization": "Bearer " + KEY, "Content-Type": "application/json"})
    text = json.load(urllib.request.urlopen(q, timeout=120))["choices"][0]["message"]["content"]
    return text, json.loads(text)
def one(run, arm):
    ev = [json.loads(l) for l in open(glob.glob(run + "/*/trace.jsonl")[0])]; frames = glob.glob(run + "/*/frames")[0]
    first = next(e for e in ev if e["event"] == "planner_request" and "Goal now:" in e["prompt"]); t = first["tick"]; p = first["prompt"]
    if "notes" in arm: p = "\n".join(l + next((n for k, n in NOTES.items() if l.startswith("Did: " + k)), "") for l in p.split("\n"))
    if "parts" in arm: p = p.replace("If it did not, do it again.", "If it did not, do it again." + PARTS)
    i = p.index("\nGoal: ") + 1; j = p.index("The screen just before it:") + len("The screen just before it:")
    pic = lambda k: picture(f"{frames}/tick_{k:03}_raw.png")
    m = [{"role": "system", "content": p[:i].strip()}, {"role": "user", "content": [{"type": "text", "text": p[i:j]}, pic(t - 1), {"type": "text", "text": p[j:].strip()}, pic(t)]}]
    said = []
    for k in range(t, t + 3):
        text, a = ask(m); said.append(f"{a['action']} {a['target'][:40]} | {a['progress'][:110]}")
        if a["action"] == "done": return "bad", said
        low = a["target"].lower()
        if "back" in low or "home" in low or "rill" in low or "dunbr" in low or a["action"] in ("key", "scroll_down", "scroll_up"): return "good", said
        if not ("ostrel" in low or "story 1" in low or "save" in low or "#1" in low): return "other", said
        if k + 1 > t + 2: break
        step = f'click "{a["target"]}". Screen changed'
        m += [{"role": "assistant", "content": text}, {"role": "user", "content": [{"type": "text", "text": f"New since last turn:\nDid: {step}.{' ' + a['progress'] if a['progress'] else ''}\n\nTurn {k + 2} of 24.\nWindow: The Daily Ledger - Google Chrome for Testing\nLast action: {step}: yes (0.300)."}, pic(k + 1)]}]
    return "other", said
runs = [f"{ROOT}/runs/local/{r}-news-read-most-read-save-first" for r in ("tm-r1-all", "tm-r2-plain", "tm-r3-plain")]
jobs = [(r, a) for _ in range(N) for r in runs for a in ("now", "notes", "parts", "notes+parts")]
with ThreadPoolExecutor(4) as pool: out = list(pool.map(lambda x: one(*x), jobs))
for a in ("now", "notes", "parts", "notes+parts"):
    v = [o for (r, b), o in zip(jobs, out) if b == a]; print(f"{a:12} {len(v)} walks:", ", ".join(f"{k} {sum(o[0] == k for o in v)}" for k in ("bad", "good", "other")))
    for kind in ("bad", "other", "good"):
        for o in [o for o in v if o[0] == kind][:2]: print("     ", kind, " // ".join(o[1]))
