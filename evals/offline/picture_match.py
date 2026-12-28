"""F5: can code alone find a saved button again, from a small picture of it?

Two passed runs of the same task: cut a patch around a click of run A, look for it on the screen of run B on which the
same-named click was made, and on a screen of B where that click was not made (there it should not be found, unless the
button is simply there too, so only "found somewhere else than at the right place" is counted as a risk on the first one).
Run: uv run -q --no-project --with pillow --with numpy python evals/offline/picture_match.py [PAIRS]
"""
import collections, glob, json, os, random, re, statistics as S, sys, time
import numpy as np
from PIL import Image

W, H = 1280, 800
HALF = (48, 14)                    # half of the patch, in pixels
LITTLE = {"the", "a", "button", "link", "in", "of", "on", "field", "icon", "for", "to", "at"}
words = lambda s: set(re.findall(r"[a-z0-9]+", s.lower())) - LITTLE
alike = lambda a, b: len(words(a) & words(b)) / max(1, len(words(a) | words(b))) >= .6

def spot(action):
    if isinstance(action, dict):
        at = action.get("at") or action.get("point")
        if isinstance(at, dict) and "x" in at: return at["x"] * W, at["y"] * H
        for v in action.values():
            p = spot(v)
            if p: return p

def grey(path):
    return np.asarray(Image.open(path).convert("L").resize((W, H)), dtype=np.float32)

def find(patch, screen):
    """Mean squared difference of the patch at every place, by way of the frequencies. Returns the best place and its error."""
    ph, pw = patch.shape; size = screen.shape
    cross = np.fft.irfft2(np.fft.rfft2(screen) * np.conj(np.fft.rfft2(patch, size)), size)[:size[0] - ph + 1, :size[1] - pw + 1]
    sq = np.pad(np.cumsum(np.cumsum(screen.astype(np.float64) ** 2, 0), 1), ((1, 0), (1, 0)))
    energy = sq[ph:, pw:] - sq[:-ph, pw:] - sq[ph:, :-pw] + sq[:-ph, :-pw]
    err = np.sqrt(np.maximum(energy - 2 * cross + float((patch.astype(np.float64) ** 2).sum()), 0) / patch.size)
    y, x = np.unravel_index(np.argmin(err), err.shape)
    good = int((err < 6).sum())
    return x + pw / 2, y + ph / 2, float(err[y, x]), good

def places(patch, screen):
    """The places the engine would accept: mean difference of at most half a grey step, places within 4 pixels are one."""
    ph, pw = patch.shape; size = screen.shape
    cross = np.fft.irfft2(np.fft.rfft2(screen) * np.conj(np.fft.rfft2(patch, size)), size)[:size[0] - ph + 1, :size[1] - pw + 1]
    sq = np.pad(np.cumsum(np.cumsum(screen.astype(np.float64) ** 2, 0), 1), ((1, 0), (1, 0)))
    err = (sq[ph:, pw:] - sq[:-ph, pw:] - sq[ph:, :-pw] + sq[:-ph, :-pw] - 2 * cross + float((patch.astype(np.float64) ** 2).sum())) / patch.size
    out = []
    for y, x in np.argwhere(err <= 128)[:20000]:     # a mean of 0.5 can never have a mean square above 0.5 * 255
        if np.abs(screen[y:y + ph, x:x + pw] - patch).mean() <= .5 and not any((x - u) ** 2 + (y - v) ** 2 <= 16 for u, v in out): out.append((int(x), int(y)))
    return out

runs = collections.defaultdict(list)
for card in glob.glob("runs/local/*/scorecard.json"):
    n = card.split("/")[2]
    for r in json.load(open(card))["results"]:
        d = f"runs/local/{n}/{os.path.basename(r['run_dir'] or '-')}"
        if r["passed"] and os.path.exists(d + "/frames/tick_000_raw.png"): runs[r["scenario_id"]].append(d)

def clicks(d):
    out = []
    for l in open(d + "/trace.jsonl"):
        if '"action_exec"' not in l: continue
        e = json.loads(l); p = spot(e["action"]); f = f"{d}/frames/tick_{e['tick']:03}_raw.png"
        if p and e["target"] and os.path.exists(f): out.append((e["target"], p, f))
    return out

rnd = random.Random(3); limit = int(sys.argv[1]) if len(sys.argv) > 1 else 2
rows, times, strict, stop = [], [], [], time.time() + 100
order = [(t, i) for i in range(limit) for t in sorted(runs)]
for task, _ in order:
    if len(runs[task]) < 2 or time.time() > stop: continue
    a, b = (clicks(d) for d in rnd.sample(runs[task], 2)); used = set()
    for name, p, f in a:
        j = next((j for j, q in enumerate(b) if j not in used and alike(name, q[0])), None)
        if j is None: continue
        used.add(j); x, y = int(p[0]), int(p[1]); s = grey(f)
        patch = s[max(0, y - HALF[1]):y + HALF[1], max(0, x - HALF[0]):x + HALF[0]]
        if patch.shape[0] < 20 or patch.shape[1] < 60: continue
        t = time.time(); fx, fy, err, good = find(patch, grey(b[j][2])); times.append(time.time() - t)
        cx = fx + (x - (max(0, x - HALF[0]) + patch.shape[1] / 2)); cy = fy
        if patch.std() >= 5 and patch.shape == (28, 96):
            other = grey(b[j][2]); at = places(patch, other); off = lambda q: (abs(q[0] + x - max(0, x - HALF[0]) - b[j][1][0]), abs(q[1] + 14 - b[j][1][1]))
            gone = other.copy(); right = [q for q in at if off(q)[0] <= 250 and off(q)[1] <= 20]
            for u, v in right: gone[v:v + 28, u:u + 96] = 128          # paint over the saved button and look again
            left = places(patch, gone) if right else []
            strict.append((task, name, len(at), len(at) == 1 and not right, off(at[0]) if at else None, len(right) == 1 and len(left) == 1, b[j][2], f, p))
        rows.append((task, name, err, good, abs(cx - b[j][1][0]), abs(cy - b[j][1][1]), float(patch.std())))
print(f"{len(rows)} saved clicks looked for again, {len({r[0] for r in rows})} tasks, {S.median(times)*1000:.0f} ms each in Python")
for top in (3, 6, 12):
    k = [r for r in rows if r[2] <= top]; near = [r for r in k if r[5] <= 20 and r[4] <= 250]; one = [r for r in k if r[3] <= 40 and r[6] >= 5]
    far = [r for r in one if not (r[5] <= 20 and r[4] <= 250)]
    print(f"error up to {top:2}: found {len(k)} ({len(k)/len(rows):.0%}), at the right place {len(near)}; only one place fits and not blank: {len(one)}, of those elsewhere {len(far)}")
print("found, but elsewhere:"); [print("  ", r[0], "|", r[1][:50], "| error", round(r[2], 1), "| off by", round(r[4]), round(r[5])) for r in rows if r[2] <= 6 and r[3] <= 40 and r[6] >= 5 and not (r[5] <= 20 and r[4] <= 250)][:14]
print("not found:"); [print("  ", r[0], "|", r[1][:50], "| best error", round(r[2], 1)) for r in [r for r in rows if r[2] > 6][:12]]

n = len(strict); one = [r for r in strict if r[2] == 1]
print(f"\nas the engine counts: {n} patches, one place {len(one)}, several {sum(r[2] > 1 for r in strict)}, nowhere {sum(r[2] == 0 for r in strict)}")
print(f"one place, but not where the other run clicked: {sum(r[3] for r in strict)}; saved button painted over and still one place left: {sum(r[5] for r in strict)}")
for r in strict:
    if r[3] or r[5]: print("  ", "ELSEWHERE" if r[3] else "GONE     ", r[0], "|", r[1][:50], "| off by", *(round(v) for v in r[4]), "|", r[7], "at", *(round(v) for v in r[8]), "->", r[6])
