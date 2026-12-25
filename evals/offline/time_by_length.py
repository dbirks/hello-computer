# Run: python3 evals/offline/time_by_length.py PREFIX [MINUTES]   (PREFIX of folders in runs/local, for example p18-)
# Median time of a planner call by length of the prompt, in steps of MINUTES (default 30). Shows the phases in
# which the server gets slower with every picture in the prompt. Times are the local time of this computer.
import collections as C, datetime as D, glob, json, os, statistics as S, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
step, edge = int(sys.argv[2]) if len(sys.argv) > 2 else 30, (4, 8, 14, 30, 50, 10**9)
W = C.defaultdict(lambda: C.defaultdict(list))
for f in glob.glob(R + sys.argv[1] + "*/2026*/trace.jsonl"):
    t0 = D.datetime.strptime(f.split("/")[-2][:15], "%Y%m%d-%H%M%S").replace(tzinfo=D.timezone.utc).astimezone()
    for l in open(f):
        if '"planner_response"' not in l: continue
        e = json.loads(l); t = t0 + D.timedelta(milliseconds=e["t_ms"])
        k = t.replace(minute=t.minute // step * step, second=0, microsecond=0); p = e["usage"]["prompt_tokens"] / 1000
        W[k][next(i for i, x in enumerate(edge) if p < x)].append(e["latency_ms"] / 1000)
print("from         " + "".join(f"{b:>13}" for b in ("under 4k", "4-8k", "8-14k", "14-30k", "30-50k", "50k and up")) + "   median s (calls)")
for k in sorted(W): print(k.strftime("%d %b %H:%M"), "".join(f"{(f'{S.median(W[k][b]):.1f} ({len(W[k][b])})' if len(W[k][b]) > 4 else '-'):>13}" for b in range(6)))
