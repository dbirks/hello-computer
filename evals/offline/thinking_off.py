# Does a model get faster without its hidden thinking, and does it still point well?
# Our own instructions and answer format, labelled screens from evals/grounding/data. One line per model and switch.
# Run: . scripts/env.sh; python3 -I evals/offline/thinking_off.py TARGETS [MODEL:SWITCH ...]     switches: low, none, off, both
import base64, concurrent.futures as F, json, os, random, re, statistics as S, sys, time, urllib.error, urllib.request
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BASE, KEY = os.environ["PLANNER_BASE_URL"].rstrip("/"), os.environ["PLANNER_API_KEY"]
SWITCH = {"low": {"reasoning_effort": "low"}, "none": {"reasoning_effort": "none"},
          "off": {"chat_template_kwargs": {"enable_thinking": False}},
          "both": {"reasoning_effort": "none", "chat_template_kwargs": {"enable_thinking": False}}}
rows = [json.loads(l) for l in open(ROOT + "/evals/grounding/data/targets.jsonl")]
sample = random.Random(7).sample(rows, int(sys.argv[1]))
rules = re.search(r'r#"(You operate a Linux desktop.*?)"#', open(ROOT + "/crates/core-engine/src/direct.rs").read(), re.S).group(1)
rules += '\nAnswer with JSON only: {"seen": one sentence, "action": word, "target": short name, "x": 0 to 1000, "y": 0 to 1000, "progress": one sentence}'
pics = {r["image"]: base64.b64encode(open(f"{ROOT}/evals/grounding/data/{r['image']}", "rb").read()).decode() for r in sample}

def ask(model, switch, row):
    boxes = [r["box"] for r in rows if r["image"] == row["image"] and r["label"] == row["label"]]
    msg = [{"role": "system", "content": rules}, {"role": "user", "content": [
        {"type": "text", "text": f"Goal: Click \"{row['label']}\".\n\nSo far:\nNothing yet."},
        {"type": "image_url", "image_url": {"url": "data:image/png;base64," + pics[row["image"]]}}]}]
    body = {"model": model, "max_tokens": 1200, "messages": msg, **SWITCH[switch]}
    req = urllib.request.Request(BASE + "/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json", "Authorization": "Bearer " + KEY})
    t = time.time()
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            head = {k.lower(): v for k, v in resp.headers.items()}
            r = json.load(resp)
    except (urllib.error.URLError, TimeoutError) as e:
        return None, 0, False, 0, str(e)[:40], {}
    took, u = time.time() - t, r["usage"]
    try:
        a = json.loads(re.search(r"\{.*\}", r["choices"][0]["message"]["content"] or "", re.S)[0])
        x, y = float(a["x"]) / 1000, float(a["y"]) / 1000
        hit = any(b[0] <= x <= b[2] and b[1] <= y <= b[3] for b in boxes)
    except (TypeError, ValueError, KeyError):
        hit = False
    return took, u["completion_tokens"], hit, (u.get("prompt_tokens_details") or {}).get("cached_tokens", 0) / u["prompt_tokens"], r.get("model"), head

if __name__ == "__main__":
    arms = [a.rsplit(":", 1) for a in sys.argv[2:]] or [[m, s] for m in ("mistral-5-nano-95b-a7b", "qwen4-35b-a3b") for s in ("low", "none", "off", "both")]
    with F.ThreadPoolExecutor(2) as pool:
        jobs = {(m, s): [] for m, s in arms}
        for row in sample:
            for m, s in arms:
                jobs[m, s].append(pool.submit(ask, m, s, row))
        for (m, s), fs in jobs.items():
            got = [f.result() for f in fs]; ok = [g for g in got if g[0]]
            if not ok:
                print(m, s, "no answers", got[0][4]); continue
            print(f"{m:24}{s:6}{len(ok):3} of {len(got)} answered, median {S.median(g[0] for g in ok):.2f} s, {S.median(g[1] for g in ok):4.0f} tokens, "
                  f"hits {sum(g[2] for g in ok)}, cached {S.mean(g[3] for g in ok):.0%}, answered by {sorted({str(g[4]) for g in ok})}", flush=True)
        names = sorted({k for g in ok for k in g[5]})
        print("response headers:", [n for n in names if not n.startswith(("access-", "content-", "cf-", "date"))])
