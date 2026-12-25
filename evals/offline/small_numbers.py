# Run: . scripts/env.sh; uv run --no-project --with pillow python evals/offline/small_numbers.py [PICTURES]
# Offline (E15c): does the planner still read small numbers when the screenshot is sent smaller? Every picture is a
# made-up text editor of 1280x800 with a phone number, an amount and a date in type of 12 to 15 pixels.
# Rule: half size gets no more than 1 in 100 values more wrong than full size.
import base64, collections, concurrent.futures as F, glob, io, json, os, random, sys, urllib.request
from PIL import Image, ImageDraw, ImageFont
BASE, KEY = os.environ["PLANNER_BASE_URL"], os.environ["PLANNER_API_KEY"]
MODEL = os.environ.get("PLANNER_MODEL", "mistral-5-nano-95b-a7b")
FONTS = [f for f in glob.glob("/usr/share/fonts/**/*.ttf", recursive=True) if os.path.basename(f) in ("DejaVuSans.ttf", "DejaVuSansMono.ttf", "LiberationSans-Regular.ttf", "LiberationMono-Regular.ttf")]
SIZES = {"full": 1.0, "3/4": 0.75, "1/2": 0.5}
FILLER = "Meeting notes|Attendees: Priya, Dana, Sam|Check the mail before noon|Quiet week, no visitors|The printer is out of toner again|Ask about the blue folders|Bring the spare keys".split("|")

def picture(rnd):
    want = {"phone": f"555-{rnd.randrange(10000):04}", "amount": f"{rnd.randrange(10, 1000)}.{rnd.randrange(100):02}", "date": f"{rnd.randrange(2020, 2030)}-{rnd.randrange(1, 13):02}-{rnd.randrange(1, 29):02}"}
    lines = [f"Call the office on {want['phone']}", f"Total due: {want['amount']}", f"Pay before {want['date']}"] + rnd.sample(FILLER, 4)
    rnd.shuffle(lines)
    size, dark = rnd.randrange(12, 16), rnd.random() < 0.3
    im = Image.new("RGB", (1280, 800), (43, 43, 43) if dark else (255, 255, 255)); d = ImageDraw.Draw(im)
    d.rectangle((0, 0, 1280, 60), fill=(70, 70, 70) if dark else (225, 225, 225))
    font = ImageFont.truetype(rnd.choice(sorted(FONTS)), size); x, y = rnd.randrange(8, 500), rnd.randrange(70, 500)
    for i, l in enumerate(lines): d.text((x, y + i * round(size * 1.4)), l, font=font, fill=(230, 230, 230) if dark else (20, 20, 20))
    return im, want

def call(im, scale):
    if scale < 1: im = im.resize((round(im.width * scale), round(im.height * scale)), Image.LANCZOS)
    b = io.BytesIO(); im.save(b, "JPEG", quality=90)
    keys = ("phone", "amount", "date"); schema = {"type": "object", "properties": {k: {"type": "string"} for k in keys}, "required": list(keys), "additionalProperties": False}
    body = {"model": MODEL, "max_tokens": 2000, "temperature": 1.0, "reasoning_effort": "low", "messages": [{"role": "user", "content": [
        {"type": "text", "text": "Copy the phone number, the total due and the date from this screenshot, exactly as written."},
        {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + base64.b64encode(b.getvalue()).decode()}}]}],
        "response_format": {"type": "json_schema", "json_schema": {"name": "values", "strict": True, "schema": schema}}}
    rq = urllib.request.Request(BASE + "/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json", "Authorization": "Bearer " + KEY})
    for _ in range(3):
        try: return json.loads(json.load(urllib.request.urlopen(rq, timeout=90))["choices"][0]["message"]["content"])
        except Exception as e: error = type(e).__name__
    return {"error": error}

rnd = random.Random(15); P = [picture(rnd) for _ in range(int(sys.argv[1]) if len(sys.argv) > 1 else 80)]
assert FONTS, "no known font found"
jobs = [(i, n) for i in range(len(P)) for n in SIZES]; rnd.shuffle(jobs)
with F.ThreadPoolExecutor(3) as pool: got = dict(zip(jobs, pool.map(lambda j: call(P[j[0]][0], SIZES[j[1]]), jobs)))
print(f"{len(P)} pictures, {MODEL}, fonts {len(FONTS)}")
for n in SIZES:
    c, wrong, failed = collections.Counter(), [], 0
    for i, (_, want) in enumerate(P):
        g = got[i, n]
        if "error" in g: failed += 1; continue
        for k, v in want.items():
            ok = g[k].strip().lstrip("$€£ ") == v; c[k, ok] += 1
            if not ok: wrong.append((v, g[k]))
    total = sum(c.values())
    print(f"{n:5} wrong {len(wrong)} of {total} ({len(wrong) / max(total, 1):.1%}); " + ", ".join(f"{k} {c[k, False]}" for k in ("phone", "amount", "date")) + f"; no answer {failed}; {wrong[:6]}")
