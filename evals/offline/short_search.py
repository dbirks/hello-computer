"""F14: when Mistral adapts a recipe to a similar goal, does the search text stay as short as the old one?
Run: . scripts/env.sh; python3 -I evals/offline/short_search.py RECIPE-FOLDER [REPEATS]
New goals written for this test, for known recipes that search. None of them is a goal of the sibling set."""
import json, os, re, subprocess, sys, urllib.request
from concurrent.futures import ThreadPoolExecutor
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
src = subprocess.run(["git", "show", "exp/r3-chain:crates/core-engine/src/replay/fast_fit.rs"], cwd=ROOT, capture_output=True, text=True, check=True).stdout
now = json.loads('"' + re.sub(r"\\\n\s*", "", re.search(r'FAST_FIT_PROMPT: &str = "(.*?)";', src, re.S)[1]) + '"')
ANCHOR = "A search text names only the item itself, never a choice."
short = now.replace(ANCHOR, ANCHOR + " It has no more words than the old search text: a long phrase finds nothing."); assert short != now
GOALS = {"news-save-customs-house": ["Find the story about the tram extension in Rillfleet that opened a week earlier than planned and save it", "Find the story about the strait crossing at Verdan that reopened after three years of repairs and save it", "Find the story about the night market in Ostreli that may keep its lamps until March and save it", "Find the story about the fog in the harbour lifting and the pilots going back to signals and save it"],
 "music-play-velvet-static": ["Play the song Copper Hymn", "Play Night Bus, the one from the evening mix"], "music-add-signal-fire-late-night": ["Add the song Harbor Lights by June Marlowe to my Garden Party playlist"],
 "shop-wool-throw-fern10": ["Put the Linen Tea Towel Pair in the colour Fern in my basket and use the code FERN10", "Put the big Acacia Serving Board in Walnut in my basket and use the code FERN10"], "shop-checkout-beeswax-pillar": ["Buy the Cotton Table Runner in Sage, Long size, standard delivery, for Dana Fox, 12 River Street, Springfield, Illinois, 62704, dana@example.com"]}
def ask(job):
    task, goal, arm = job; r = json.load(open(f"{sys.argv[1]}/{task}.json")); steps = r["steps"]
    show = "\n".join(f"{i}. " + json.dumps({k: v for k, v in s.items() if k != "picture"}) for i, s in enumerate(steps, 1))
    body = {"model": "mistral-5-nano-95b-a7b", "max_tokens": 1000, "reasoning_effort": "low", "response_format": {"type": "json_object"}, "messages": [{"role": "system", "content": now if arm == "now" else short}, {"role": "user", "content": f"Old goal: {r['goal']}\nNew goal: {goal}\nNumbered old steps:\n{show}"}]}
    q = urllib.request.Request(os.environ["PLANNER_BASE_URL"].rstrip("/") + "/chat/completions", json.dumps(body).encode(), {"Authorization": "Bearer " + os.environ["PLANNER_API_KEY"], "Content-Type": "application/json"})
    a = json.loads(json.load(urllib.request.urlopen(q, timeout=120))["choices"][0]["message"]["content"]); out = []
    for c in a.get("change", []):
        old = steps[c["step"] - 1]
        if "search" in old["target"].lower() and c.get("text"): out.append((len(c["text"].split()) > len(old["action"]["text"].split()), old["action"]["text"], c["text"]))
    return a["usable"], out, len(a.get("change", [])) + len(a.get("insert", [])) + len(a.get("drop", []))
N = int(sys.argv[2]) if len(sys.argv) > 2 else 8
jobs = [(t, g, a) for _ in range(N) for t, gs in GOALS.items() for g in gs for a in ("now", "short")]
with ThreadPoolExecutor(5) as pool: res = list(pool.map(ask, jobs))
for arm in ("now", "short"):
    v = [r for j, r in zip(jobs, res) if j[2] == arm]; texts = [x for r in v for x in r[1]]
    print(f"{arm:6} {len(v)} answers, usable {sum(r[0] for r in v)}, changes per answer {sum(r[2] for r in v) / len(v):.1f}; search texts {len(texts)}, longer than the old one {sum(x[0] for x in texts)} ({sum(x[0] for x in texts) / len(texts):.0%})")
    seen = {}
    for x in texts: seen.setdefault((x[1], x[2]), 0); seen[x[1], x[2]] += 1
    for (o, n), k in sorted(seen.items(), key=lambda x: -x[1])[:16]: print(f"     {k:2}x «{o}» -> «{n}»")
