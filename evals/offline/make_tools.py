"""F9: makes the libraries of saved stretches ("tools") from recipes. Asks the planner model for names and values.

make_tools.py RECIPE-FOLDER OUT-FOLDER [TASK ...]
One library per task, made WITHOUT the recipes of its own family (the task, its siblings, its changed pages), so that a
test never uses a stretch of the very task it is tested on. The model proposes; code decides: a stretch must really
stand in the named recipe, hold no step that cannot be undone, and every value must occur in the words of its steps.
"""
import glob, json, os, re, sys, urllib.request

URL, KEY, MODEL = os.environ["PLANNER_BASE_URL"], os.environ["PLANNER_API_KEY"], os.environ.get("TOOLS_MODEL", "mistral-5-nano-95b-a7b")
RISKY = re.compile(r"\b(send|order|pay|buy|delete|remove|post|submit|checkout|confirm|subscribe|discard)\b", re.I)
ASK = """Below are saved sequences of desktop steps from one app, each from a different task. Find stretches that would be useful again in OTHER tasks of this app: a small goal of its own, such as putting one product with its options in the cart, or adding one song to a playlist.
Rules: 2 to 10 steps that follow each other in ONE sequence. Leave out stretches that only make sense in that one task. Prefer stretches that occur in several sequences. No steps that send, buy, order, delete or publish. At most 6 stretches, and none that is part of another one with the same purpose.
For each: "name" (lower case letters and _), "what" (one sentence: what it does, and what must be on the screen before it starts), "from" (the name right after ## of the one sequence it is copied from, before the colon), "first" and "last" (the step numbers there), and "values": everything that differs from use to use, each with "name" and "example", the example written exactly as it stands in the steps.
Answer with JSON only: {"tools":[{"name":"","what":"","from":"","first":1,"last":4,"values":[{"name":"","example":""}]}]}"""

family = lambda t: re.sub(r"-(sib2?|late|slow|moved|panel)$", "", t)
app = lambda t: next(w for w in t.split("-") if w in ("mail", "music", "news", "shop", "desktop"))
recipes = {os.path.basename(f)[:-5]: json.load(open(f)) for f in sorted(glob.glob(sys.argv[1] + "/*.json"))}

def ask(text):
    body = {"model": MODEL, "temperature": 0, "max_tokens": 6000, "messages": [{"role": "user", "content": text}]}
    q = urllib.request.Request(URL.rstrip("/") + "/chat/completions", json.dumps(body).encode(), {"Authorization": "Bearer " + KEY, "Content-Type": "application/json"})
    out = json.load(urllib.request.urlopen(q, timeout=240))["choices"][0]["message"]["content"]
    return json.loads(out[out.index("{"):out.rindex("}") + 1])["tools"]

def build(t, known):
    """The tool as the engine reads it, or the reason why not."""
    # The model may write the whole heading ("name: goal") or the goal alone.
    hit = [n for n, r in known.items() if t["from"].strip(" #").split(":")[0] == n or t["from"].strip() == r["goal"]]
    if len(hit) != 1: return "unknown recipe " + t["from"][:60]
    t["from"] = hit[0]
    steps = json.loads(json.dumps(known[t["from"]]["steps"][t["first"] - 1:t["last"]]))
    if not 2 <= len(steps) <= 12: return "length"
    if any(s["risky"] or RISKY.search(s["target"]) for s in steps): return "risky step"
    if not re.fullmatch(r"[a-z_]+", t["name"]): return "name"
    values = sorted(t["values"], key=lambda v: -len(v["example"])); used = set()
    for v in values:
        v["name"] = re.sub(r"[^a-z_]", "_", v["name"].lower())
        if len(v["example"]) < 2: return "empty example"
    for s in steps:
        for v in values:
            for where, box in (("target", s), ("text", s["action"])):
                new = re.sub(re.escape(v["example"]), "{" + v["name"] + "}", box.get(where) or "", flags=re.I)
                if new != (box.get(where) or ""): box[where] = new; used.add(v["name"])
        if "{" in s["target"]: s.pop("picture", None)
    if used != {v["name"] for v in values}: return "value not in the steps: " + ", ".join({v["name"] for v in values} - used)
    typed = [s["action"].get("text") for s in steps if s["action"].get("text") and "{" not in s["action"]["text"]]
    if typed: return "typed text without a value: " + typed[0][:40]
    return {"name": t["name"], "what": t["what"], "values": [{"name": v["name"], "example": v["example"]} for v in t["values"]], "steps": steps}

os.makedirs(sys.argv[2], exist_ok=True); done = {}
for task in sys.argv[3:] or sorted(recipes):
    known = {n: r for n, r in recipes.items() if app(n) == app(task) and family(n) != family(task)}
    key = tuple(known)
    if key not in done:
        lines = [f"\n## {n}: {r['goal']}\n" + "\n".join(f"{i}. {s['action']['kind']} {s['target']}" + (f" | text: {s['action']['text'][:80]}" if s["action"].get("text") else "") for i, s in enumerate(r["steps"], 1)) for n, r in known.items()]
        good, names = [], set()
        for t in ask(ASK + "\n" + "\n".join(lines)):
            made = build(t, known)
            if isinstance(made, str) or made["name"] in names: print(f"   refused {t['name']}: {made if isinstance(made, str) else 'name twice'}"); continue
            names.add(made["name"]); good.append(made)
        done[key] = good
    json.dump({"tools": done[key]}, open(f"{sys.argv[2]}/{task}.json", "w"), ensure_ascii=False, indent=1)
    print(f"{task}: " + ", ".join(f"{t['name']}({', '.join(v['name'] for v in t['values'])}) {len(t['steps'])} steps" for t in done[key]))
