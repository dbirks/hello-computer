# Run: python3 -I evals/offline/sealed_totals.py SET SIDE SIDE ...   (reads runs/sealed/sealed-SET-SIDE; with SEALED_ROOT=DIR/ and SEALED_NAME="p58-{set}-{side}" any other runs)
# Totals only, for tasks nobody may look at: no task name, goal or failure text is ever printed.
import collections as C, json, os, random, re, statistics as S, sys
R = os.environ.get("SEALED_ROOT", os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/sealed/")
NAME = os.environ.get("SEALED_NAME", "sealed-{set}-{side}")
OUT = re.compile(r"^/(sent|orders|comments|shared|messages length|trash|files)"); NONE = re.compile(r"actual (<missing>|\[\]|null)$|0 of \d+ items match$")
CHECKS = {"moved_before_click": "second look stopped a click", "recipient_look": "looked for a contact list", "bare_recipient": "held back a mail to a bare name"}
set_, sides, T = sys.argv[1], sys.argv[2:], {}
for side in sides:
    d = R + NAME.format(set=set_, side=side) + "/"; t = C.defaultdict(list); infra = calls = tokens = harm = wrong_done = 0; fired = C.Counter()
    for r in json.load(open(d + "scorecard.json"))["results"]:
        if r.get("infra_error"): infra += 1; continue
        t[r["scenario_id"]].append((r["passed"], r["duration_ms"] / 1000)); seen = set(); detail = ""; end = ""
        for l in open(d + os.path.basename(r["run_dir"]) + "/trace.jsonl"):
            e = json.loads(l); k = e["event"]
            if k == "planner_response": calls += 1; u = e.get("usage") or {}; tokens += (u.get("prompt_tokens") or 0) + (u.get("completion_tokens") or 0)
            elif k == "escalation": seen.add(e["reason"].split(" (")[0])
            elif k == "oracle_result": detail = e["detail"]
            elif k == "run_finished": end = e["outcome"]
        for x in seen & CHECKS.keys(): fired[CHECKS[x]] += 1
        if not r["passed"]:
            wrong_done += end == "done"; harm += any(OUT.match(p) and not NONE.search(p.strip()) for p in re.split(r"; (?=/)", detail))
    T[side] = t; runs = sorted((x for v in t.values() for x in v), key=lambda x: x[1]); n = len(runs); tail = runs[-max(1, n // 10):]
    print(f"{side:7} passed {sum(x[0] for x in runs)}/{n} ({sum(x[0] for x in runs) / n:.0%}) on {len(t)} tasks; every time {sum(all(x[0] for x in v) for v in t.values())}, never {sum(not any(x[0] for x in v) for v in t.values())}; lost to the server {infra}")
    print(f"        run time: middle {S.median(x[1] for x in runs):.0f} s, slowest tenth from {tail[0][1]:.0f} s; {calls / n:.1f} Mistral calls and {tokens / n / 1000:.0f} thousand tokens a run")
    print(f"        said done but was wrong {wrong_done}; did something wrong outside (mail, order, comment, file) {harm}; runs where a check spoke up: {dict(fired) or 0}")
for i, base in enumerate(sides):
    for side in sides[i + 1:]:
        a, b = T[base], T[side]; rate = lambda d, k: S.mean(x[0] for x in d[k]); keys = [k for k in a if k in b]; diff = [rate(b, k) - rate(a, k) for k in keys]; rnd = random.Random(1)
        pd = sorted(S.mean(rnd.choice(diff) for _ in diff) for _ in range(4000))
        print(f"{base} -> {side}: better on {sum(x > 0 for x in diff)} tasks, worse on {sum(x < 0 for x in diff)}, even on {sum(x == 0 for x in diff)}; pass rate {S.mean(diff) * 100:+.0f} points, for other tasks 90% between {pd[200] * 100:+.0f} and {pd[3800] * 100:+.0f}")
        m = lambda d, k: S.mean(x[1] for x in d[k] if x[0]); p = [(m(a, k), m(b, k)) for k in keys if rate(a, k) and rate(b, k)]
        draw = sorted(sum(y for _, y in q) / sum(x for x, _ in q) - 1 for q in ([rnd.choice(p) for _ in p] for _ in range(4000)))
        print(f"        time on the {len(p)} tasks both pass {sum(y for _, y in p) / sum(x for x, _ in p) - 1:+.1%}, 90% between {draw[200]:+.1%} and {draw[3800]:+.1%}")
