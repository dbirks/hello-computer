"""F15: can Mistral write the recipe for a NEW task from the recipes of OTHER tasks in the same app? One text call.
Run: . scripts/env.sh; python3 -I evals/offline/compose.py RECIPE-FOLDER OUT-FOLDER [TASK ...]
Leaves out the task's own family (siblings, changed pages). Writes OUT-FOLDER/<task>.json as an ordinary recipe without
pictures, and OUT-FOLDER/seconds.json with the time of each call. Prints how many recorded steps the plan contains, in
the same order, and how many planned steps have no counterpart."""
import difflib, glob, json, os, re, sys, time, urllib.request
family = lambda t: re.sub(r"-(sib2?|late|slow|moved|panel)$", "", t); app = lambda t: next(w for w in t.split("-") if w in ("mail", "music", "news", "shop", "desktop"))
rec = {os.path.basename(f)[:-5]: json.load(open(f)) for f in sorted(glob.glob(sys.argv[1] + "/*.json"))}
RULES = """You plan the steps of a desktop agent for a new goal. Below are saved sequences from the same app that worked for other goals. Write the sequence for the new goal in the same way: copy the way the app is used, with the names, texts and choices of the new goal.
Rules: Take over kind, target wording and fields from the saved steps wherever the same control is used. Name each target by what is visible: its label and kind. A search text is short, one to three words that surely stand in the name. If the goal needs a control that no sequence shows, name it as it would be labelled. Leave out steps the new goal does not need. Never invent facts such as addresses or codes. "risky" is true for steps that send, order, pay, delete or publish. If a step needs something that must first be read on the screen (a number from an email, the best price), still write the step, leave its text empty and set "look" true; then go on with the following steps. Stop where the goal is reached.
Answer with JSON only, compact, on one line. Leave out every field that is empty, 0 or false. The full shape: {"steps":[{"kind":"click","target":"","text":"","replace":false,"submit":false,"amount":0,"keys":"","risky":false,"look":false}]}"""
P = {"kind": {"type": "string", "enum": ["click", "double_click", "right_click", "hover", "fill", "type_at_cursor", "key", "scroll_down", "scroll_up"]}, "target": {"type": "string"}, "text": {"type": "string"}, "replace": {"type": "boolean"}, "submit": {"type": "boolean"}, "amount": {"type": "integer"}, "keys": {"type": "string"}, "risky": {"type": "boolean"}, "look": {"type": "boolean"}}
SCHEMA = {"type": "object", "properties": {"steps": {"type": "array", "items": {"type": "object", "properties": P, "required": ["kind", "target"], "additionalProperties": False}}}, "required": ["steps"], "additionalProperties": False}
F = ("text", "replace", "submit", "amount", "keys")
def line(s): return json.dumps({"kind": s["action"]["kind"], "target": s["target"], **{k: s["action"][k] for k in F if s["action"].get(k)}, **({"risky": True} if s["risky"] else {})}, ensure_ascii=False)
def ask(text):
    body = {"model": "mistral-5-nano-95b-a7b", "max_tokens": 9000, "reasoning_effort": "low", "response_format": {"type": "json_schema", "json_schema": {"name": "plan", "schema": SCHEMA}}, "messages": [{"role": "system", "content": RULES}, {"role": "user", "content": text}]}
    q = urllib.request.Request(os.environ["PLANNER_BASE_URL"].rstrip("/") + "/chat/completions", json.dumps(body).encode(), {"Authorization": "Bearer " + os.environ["PLANNER_API_KEY"], "Content-Type": "application/json"})
    t = time.time(); out = json.load(urllib.request.urlopen(q, timeout=240))["choices"][0]["message"]["content"]; return json.loads(out[out.index("{"):out.rindex("}") + 1])["steps"], time.time() - t
LITTLE = {"the", "a", "in", "of", "on", "for", "to", "at", "button", "link", "field", "icon", "row", "result", "search", "s", "option", "swatch"}
words = lambda t: set(re.findall(r"[a-z0-9]+", t.lower())) - LITTLE
def same(a, b):
    x, y = words(a["target"]), words(b["target"]); k = {a["action"]["kind"], b["action"]["kind"]}
    return (len(k) == 1 or k == {"fill", "type"}) and (a["target"] == b["target"] or bool(x & y) and len(x & y) / min(len(x), len(y)) >= .5 or not x and not y)
def tidy(s):
    """An incomplete step would be refused or do nothing: what is missing is filled in or goes to Mistral."""
    a = s["action"]; k = a["kind"]
    if k == "key" and not a["keys"]: a["keys"], a["text"] = a["text"], ""
    if k == "key" and not a["keys"]: a["kind"] = "click"
    if k.startswith("scroll") and not a["amount"]: a["amount"] = 5
    if k in ("fill", "type_at_cursor") and not a["text"]: s["risky"] = True
    return s
os.makedirs(sys.argv[2], exist_ok=True); secs = {}; A = B = C = 0
for t in sys.argv[3:] or rec:
    others = [n for n in rec if app(n) == app(t) and family(n) != family(t)]
    text = "\n".join(f"## Goal: {rec[n]['goal']}\n" + "\n".join(line(s) for s in rec[n]["steps"]) + "\n" for n in others) + f"\n## New goal: {rec[t]['goal']}"
    raw, secs[t] = ask(text); steps = []
    for s in raw:
        steps.append(tidy({"action": {"kind": s["kind"], "text": s.get("text") or "", "replace": bool(s.get("replace")), "submit": bool(s.get("submit")), "amount": int(s.get("amount") or 0), "keys": s.get("keys") or ""}, "target": s["target"], "risky": bool(s.get("risky") or s.get("look"))}))
    json.dump({"goal": rec[t]["goal"], "steps": steps}, open(f"{sys.argv[2]}/{t}.json", "w"), ensure_ascii=False, indent=1)
    real = rec[t]["steps"]; L = [[0] * (len(steps) + 1) for _ in range(len(real) + 1)]
    for i, a in enumerate(real):
        for j, b in enumerate(steps): L[i + 1][j + 1] = L[i][j] + 1 if same(a, b) else max(L[i][j + 1], L[i + 1][j])
    n = L[-1][-1]; A += n; B += len(real); C += len(steps)
    print(f"{t:40} {n:2} of {len(real):2} recorded steps planned, {len(steps) - n:2} extra, {secs[t]:.1f} s")
    if "-v" in os.environ.get("SHOW", ""): print("     real:", " > ".join(s["target"][:28] for s in real)); print("     plan:", " > ".join(s["target"][:28] + (f" «{s['action']['text'][:20]}»" if s["action"]["text"] else "") for s in steps))
json.dump(secs, open(sys.argv[2] + "/seconds.json", "w")); print(f"\nall: {A} of {B} recorded steps planned ({A / B:.0%}); {C - A} of {C} planned steps have no counterpart ({1 - A / C:.0%}); a call takes {sum(secs.values()) / len(secs):.1f} s")
