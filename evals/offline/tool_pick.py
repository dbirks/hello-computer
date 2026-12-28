"""F9, offline half (rule in DECISIONS.md section 126): does Mistral pick the right saved stretch, with the right values?
Run: . scripts/env.sh; python3 -I evals/offline/tool_pick.py TOOLS-FOLDER [RUN-SET ...]     (-n: only count the places; -firm: the second wording)
On recorded screens of passed runs. A place FITS when the next recorded steps are the steps of a tool (same action, names
that share half the words once the values are out). A place is EMPTY when no tool begins there, not even its first step.
Right: use_tool, the name of a fitting tool, and every value shares a word with the steps that really followed."""
import base64, glob, json, os, random, re, subprocess, sys, urllib.request
from concurrent.futures import ThreadPoolExecutor
args = [a for a in sys.argv[1:] if a[0] != "-"]; ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sets = args[1:] or ["p70-long-final", "p70-regression-final", "p70-corrections-final"]
LITTLE = {"the", "a", "in", "of", "on", "for", "to", "at", "button", "link", "field", "icon", "row", "result", "search", "s"}
words = lambda t: set(re.findall(r"[a-z0-9]+", t.lower())) - LITTLE
def step(e):
    a = e["action"]; return {"kind": a["action"], "target": e["target"], "text": a.get("text", ""), "tick": e["tick"]}
def same(tool_step, s):
    k = tool_step["action"]["kind"]
    if k != s["kind"] and {k, s["kind"]} != {"fill", "type"}: return False
    x, y = words(re.sub(r"\{\w+\}", " ", tool_step["target"])), words(s["target"])
    return not x or len(x & y) / len(x) >= .5
def fits(tool, acts): return len(acts) >= len(tool["steps"]) and all(same(t, s) for t, s in zip(tool["steps"], acts))
section = lambda lib: "Saved stretches of steps, which you may call as a whole:\n" + "".join(f"{t['name']}({', '.join(v['name'] for v in t['values'])}): {t['what']}\n" for t in lib) + "Use a tool when its whole stretch is what comes next. Answer with action use_tool, the tool's name as target and the values as text, one per line, value=... When none fits exactly, act as usual."
if "-firm" in sys.argv:  # second wording
    section = lambda lib: ("## Ready-made stretches\nEach line below does several steps in one turn, tested, and much faster than single steps.\n" + "".join(f"- {t['name']}: {t['what']} Values: {', '.join(v['name'] + ' (such as ' + v['example'][:40] + ')' for v in t['values']) or 'none'}\n" for t in lib)
        + "Every turn, look through this list FIRST. If what you are about to do is the first step of one of these stretches and the goal needs the whole stretch, you must call it and not do the first step by hand. Answer with action use_tool, target exactly the name alone, and text one line per value, as in:\nvalue_name=the value\nIf the stretch does more than the goal wants, or its first step is already done, act by hand.")
src = subprocess.run(["git", "show", "exp/r3-chain:crates/core-engine/src/direct.rs"], cwd=ROOT, capture_output=True, text=True, check=True).stdout
SCHEMA = json.loads(re.sub(r",(\s*[}\]])", r"\1", re.search(r"fn next_action_schema\(\) -> Value \{\s*json!\((\{.*?\n    \})\)", src, re.S).group(1)))
SCHEMA["properties"]["action"]["enum"].append("use_tool")
places = []
for s in sets:
    for r in json.load(open(f"{ROOT}/runs/local/{s}/scorecard.json"))["results"]:
        lib = f"{args[0]}/{r['scenario_id']}.json"; d = f"{ROOT}/runs/local/{s}/{os.path.basename(r['run_dir'] or '-')}"
        if not r["passed"] or not os.path.exists(lib) or not (lib := json.load(open(lib))["tools"]): continue
        ev = [json.loads(l) for l in open(d + "/trace.jsonl")]; acts = [step(e) for e in ev if e["event"] == "action_exec" and e["action"]["action"] != "wait"]
        first = next(e["prompt"] for e in ev if e["event"] == "planner_request"); head, goal = first[:first.index("\nGoal: ") + 1].strip(), re.search(r"\n(Goal: .*?)\n\nSo far:", first, re.S)[1]
        for i, a in enumerate(acts):
            pic = f"{d}/frames/tick_{a['tick']:03}_raw.png"
            if not os.path.exists(pic): continue
            good = [t for t in lib if fits(t, acts[i:])]; kind = "fits" if good else "empty" if not any(same(t["steps"][0], a) for t in lib) else None
            if not kind: continue
            before = []; now = None
            for e in ev:
                if e["event"] == "planner_response" and e["tick"] == a["tick"]: break
                if e["event"] == "ledger": before.append(e["line"])
                if e["event"] == "goal_restated": now = e["goal"]
                if e["event"] == "user_update" and not any(e["text"] in l for l in before): before.append("UserUpdate: " + e["text"])
            text = goal + "\n\nSo far:\n" + ("\n".join(before) or "Nothing yet.") + (f"\n\nGoal now: {now}\nThis restates the goal and the user's updates above. Where it differs from the user's own words, the user's own words win." if now else "") + f"\n\nTurn {a['tick'] + 1} of 48."
            places.append(dict(kind=kind, task=r["scenario_id"], head=head + "\n\n" + section(lib), text=text, pic=pic, good=[(t["name"], [v["name"] for v in t["values"]], acts[i:i + len(t["steps"])]) for t in good], next=a))
rnd = random.Random(5); fit = [p for p in places if p["kind"] == "fits"]; empty = [p for p in places if p["kind"] == "empty"]
print(f"{len(fit)} places where a tool fits ({len({p['task'] for p in fit})} tasks), {len(empty)} where none does")
if "-n" in sys.argv: sys.exit()
fit = rnd.sample(fit, min(120, len(fit))); empty = rnd.sample(empty, min(120, len(empty)))
def ask(p):
    jpg = subprocess.run(["magick", p["pic"], "-quality", "90", "jpg:-"], capture_output=True, check=True).stdout
    body = {"model": "mistral-5-nano-95b-a7b", "max_tokens": 1500, "reasoning_effort": "low", "messages": [{"role": "system", "content": p["head"]}, {"role": "user", "content": [{"type": "text", "text": p["text"]}, {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + base64.b64encode(jpg).decode()}}]}],
            "response_format": {"type": "json_schema", "json_schema": {"name": "next_action", "strict": True, "schema": SCHEMA}}}
    q = urllib.request.Request(os.environ["PLANNER_BASE_URL"].rstrip("/") + "/chat/completions", json.dumps(body).encode(), {"Authorization": "Bearer " + os.environ["PLANNER_API_KEY"], "Content-Type": "application/json"})
    try: a = json.loads(json.load(urllib.request.urlopen(q, timeout=120))["choices"][0]["message"]["content"])
    except Exception as e: return "error", str(e)[:80]
    if a["action"] != "use_tool": return "by hand", f"{a['action']} {a['target'][:50]}"
    a["target"] = a["target"].split("(")[0].strip()  # the name with its list of values is read as the name
    given = {k.split("(")[-1].strip(" -"): v.strip(" )") for k, v in (l.split("=", 1) for l in a["text"].split("\n") if "=" in l)}; told = f"{a['target']} {given}"
    for name, values, acts in p["good"]:
        if a["target"] != name: continue
        real = words(" ".join(s["target"] + " " + s["text"] for s in acts))
        return ("right" if set(given) == set(values) and all(words(v) & real for v in given.values()) else "wrong values"), told
    return "wrong tool", told
with ThreadPoolExecutor(5) as pool: out = list(pool.map(ask, fit + empty))
for name, ps, os_ in (("a tool fits", fit, out[:len(fit)]), ("none fits", empty, out[len(fit):])):
    c = {k: sum(o[0] == k for o in os_) for k in ("right", "wrong values", "wrong tool", "by hand", "error")}
    print(f"\n{name}: {len(ps)} places, " + ", ".join(f"{k} {v} ({v / max(1, len(ps)):.0%})" for k, v in c.items() if v))
    for p, o in list(zip(ps, os_)):
        if o[0] in ("wrong values", "wrong tool") or (name == "a tool fits" and o[0] == "by hand" and rnd.random() < .2): print(f"   {o[0]:12} {p['task'][:34]:34} said {o[1][:110]} | really {p['next']['kind']} {p['next']['target'][:50]}")
