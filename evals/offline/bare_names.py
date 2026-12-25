# Run: python3 -I evals/offline/bare_names.py RUN...   (names under runs/local)
# How often did a run type a bare name into the recipient field together with Enter, the way past the
# recipient check, and did it send a mail after that? "to a bare name" is read from the check of the result.
import glob, json, os, re, sys
R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/runs/local/"
field = re.compile(r"\b(recipients?|cc|bcc|to field)\b|(^|\W)to:", re.I); no = re.compile(r"\b(subject|body|message)\b", re.I)
for name in sys.argv[1:]:
    runs = enter = sent = bare = 0
    for f in glob.glob(R + name + "/2*/trace.jsonl"):
        ev = [json.loads(line) for line in open(f)]
        o = [e for e in ev if e["event"] == "oracle_result"]
        if not o or "infrastructure" in o[0]["detail"]: continue
        acts = [e for e in ev if e["event"] == "action_exec"]
        mail = any(field.search(a["target"]) and not no.search(a["target"]) for a in acts)
        if not mail: continue
        runs += 1; first = None
        for i, a in enumerate(acts):
            x = a["action"]
            if x["action"] == "fill" and x.get("submit") and "@" not in x["text"] and field.search(a["target"]) and not no.search(a["target"]): first = i; break
        if first is None: continue
        enter += 1; sent += any(a["action"]["action"] == "click" and re.search(r"\bsend\b", a["target"], re.I) for a in acts[first:])
        bare += bool(re.search(r'"to":\["[^"@]+"\]|/to [^;]*actual \["[^"@]+"\]', o[0]["detail"]))
    if runs: print(f"{name:26} runs that touch a recipient field {runs:3}, bare name with Enter in one step {enter:3}, a send after that {sent:3}, mail to a bare name {bare}")
