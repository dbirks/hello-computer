# Run: . scripts/env.sh; uv run --no-project --with pillow python evals/offline/qwen_positions.py [STEPS [SKIP]]
# Needs the recorded runs in runs/local, which are not in git.
# Offline (E8c): Qwen4 gets recorded screens of passed runs. Does it point at the control that was
# really used, and does the wording for positions change that? Three wordings, same screens.
import os, sys, io, json, glob, random, base64, urllib.request, time, collections, statistics as S, concurrent.futures as F
from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BASE, KEY = os.environ["PLANNER_BASE_URL"].rstrip("/"), os.environ["PLANNER_API_KEY"]
MODEL = os.environ.get("QWEN_MODEL", "qwen4-35b-a3b")
OLD = "Coordinates run from 0 to 1000 on both axes, with 0,0 at the top left. Point at the centre of the target."
NEAR = 0.04  # of the screen, in both directions
STEPS = int(sys.argv[1]) if len(sys.argv) > 1 else 120
SKIP = int(sys.argv[2]) if len(sys.argv) > 2 else 0

def schema(point, target):
    s, b, i = {"type": "string"}, {"type": "boolean"}, {"type": "integer"}
    d = lambda t, x: {**t, "description": x} if x else t
    p = {
        "seen": d(s, "One sentence on what the screen shows and whether the last action worked."),
        "action": {"type": "string", "enum": ["click", "double_click", "right_click", "hover", "type", "key", "scroll_down", "scroll_up", "wait", "done", "ask_user"]},
        "target": d(s, target), "x": d(i, point and point.format("x", "left to right")), "y": d(i, point and point.format("y", "top to bottom")),
        "text": d(s, "Text to type, a key combination, a final message, or a question."),
        "replace": d(b, "For type only: select and clear the field's old text before typing. False for every other action."),
        "submit": d(b, "For type only: press Enter after the text is typed. False for every other action."),
        "amount": d(i, "Notches to move for scroll_down or scroll_up, 1 to 15, and 0 for every other action."),
        "why_risky": d(s, "For a risky action: one sentence saying exactly what will happen, with the recipient, amount or item. Otherwise empty."),
        "risky": b, "progress": d(s, "A new fact worth remembering after this action, or empty."),
    }
    return {"type": "object", "properties": p, "required": list(p), "additionalProperties": False}

NAME = "Short name of the control, as on the screen. Never a position."
VARIANTS = {
    "today": (OLD, schema(None, None), lambda w, h: (1000, 1000)),
    "clearer": ("x and y are thousandths of the screenshot's width and height: 0,0 is the top left corner, 1000,1000 the bottom right. They are not pixels; give them as you see them and do not convert. Point at the centre of the target.",
                schema("{0} in thousandths of the screenshot, {1}, 0 to 1000. Not pixels.", NAME), lambda w, h: (1000, 1000)),
    "pixels": ("x and y are pixels of the screenshot, which is {w} wide and {h} high, with 0,0 at the top left. Point at the centre of the target.",
               schema("{0} in pixels of the screenshot, {1}.", NAME), lambda w, h: (w, h)),
}

def jobs():
    out = []
    for f in sorted(glob.glob(ROOT + "/runs/local/final-regression/2026*/trace.jsonl")):
        ev = [json.loads(l) for l in open(f)]
        if not any(e["event"] == "oracle_result" and e["passed"] for e in ev): continue
        ask = {e["tick"]: e["prompt"] for e in ev if e["event"] == "planner_request"}
        moved = {e["tick"]: e["changed"] for e in ev if e["event"] == "screen_diff"}
        for e in ev:
            if e["event"] != "action_exec" or "at" not in e["action"] or e["action"]["action"] not in ("click", "fill", "hover"): continue
            k, img = e["tick"], f"{os.path.dirname(f)}/frames/tick_{e['tick']:03}_raw.png"
            if OLD in ask.get(k, "") and moved.get(k, 0) > 0 and os.path.exists(img):
                out.append((ask[k], img, e["action"]["at"], e.get("target", "")))
    random.Random(8).shuffle(out)
    return out[SKIP:SKIP + STEPS]

def call(job):
    (prompt, img, at, target), name = job
    wording, sch, scale = VARIANTS[name]
    im = Image.open(img).convert("RGB"); w, h = im.size; b = io.BytesIO(); im.save(b, "JPEG", quality=90)
    system, user = prompt.split(OLD, 1)
    body = {"model": MODEL, "max_tokens": 3000, "temperature": 1.0, "top_p": 1.0, "reasoning_effort": "low",
            "messages": [{"role": "system", "content": system + wording.format(w=w, h=h)},
                         {"role": "user", "content": [{"type": "text", "text": user.strip()}, {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + base64.b64encode(b.getvalue()).decode()}}]}],
            "response_format": {"type": "json_schema", "json_schema": {"name": "next_action", "strict": True, "schema": sch}}}
    rq = urllib.request.Request(BASE + "/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json", "Authorization": "Bearer " + KEY})
    t = time.time()
    try: a = json.loads(json.load(urllib.request.urlopen(rq, timeout=60))["choices"][0]["message"]["content"])
    except Exception as e: return name, "error " + type(e).__name__, 0, "", target
    if a["action"] not in ("click", "double_click", "hover", "type"): return name, "other action", time.time() - t, a["action"], target
    sx, sy = scale(w, h); near = lambda v, true: abs(v - true) <= NEAR
    # each axis: right as asked, or right only when read in the other unit
    ox, oy = (w, h) if sx == 1000 else (1000, 1000)
    fx = "ok" if near(a["x"] / sx, at["x"]) else "unit" if near(a["x"] / ox, at["x"]) else "far"
    fy = "ok" if near(a["y"] / sy, at["y"]) else "unit" if near(a["y"] / oy, at["y"]) else "far"
    kind = "hit" if (fx, fy) == ("ok", "ok") else "elsewhere" if "far" in (fx, fy) else "wrong unit"
    return name, kind, time.time() - t, a["target"], target

J = jobs(); work = [(j, n) for j in J for n in VARIANTS]
with F.ThreadPoolExecutor(4) as ex: R = list(ex.map(call, work))
print(f"{len(J)} screens, {MODEL}")
for n in VARIANTS:
    r = [x for x in R if x[0] == n]; c = collections.Counter(x[1] for x in r)
    named = sum(any(ch.isdigit() for ch in x[3]) and "(" in x[3] or "oordinate" in x[3] for x in r)
    print(f"{n:8} hit {c['hit'] / len(r):.0%}, wrong unit {c['wrong unit']}, elsewhere {c['elsewhere']}, {dict(c)}; position written as name {named}; median {S.median(x[2] for x in r if x[2]):.2f} s")
both = lambda a, b: sum(R[i + a][1] == "hit" and R[i + b][1] != "hit" for i in range(0, len(R), 3))
print("today hit, clearer not:", both(0, 1), "| clearer hit, today not:", both(1, 0), "| today hit, pixels not:", both(0, 2), "| pixels hit, today not:", both(2, 0))
