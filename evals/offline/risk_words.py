"""Which recorded clicks the risky words added on 29 December 2026 would gate (DECISIONS.md section 144)."""
import json,glob,re,collections
W=["subscribe","unsubscribe","publish","post comment","post a comment","post your comment","post the comment"]
OLD="send delete remove pay buy purchase order submit confirm checkout discard erase".split()
D="link links folder folders tab tabs field fields box boxes checkbox search searches".split(); EX="field fields box boxes search searches".split(); F="subscribe unsubscribe publish".split()
c=collections.Counter(); runs=set(); total=0; clicks=0; enter=collections.Counter()
for f in glob.glob("runs/local/*/*/trace.jsonl"):
    total+=1
    for l in open(f,errors="ignore"):
        if '"action_exec"' not in l: continue
        e=json.loads(l); a=e["action"]; k=a.get("action"); t=str(e.get("target")); w=re.findall(r"[a-z0-9]+",t.lower()); s=" "+" ".join(w)+" "
        if k=="press" and "enter" in json.dumps(a.get("combo",a)).lower() or k=="fill" and a.get("submit"): enter[k]+=1
        if k not in("click","press") and not(k=="fill" and a.get("submit")): continue
        clicks+=1
        if any(f" {x} " in s for x in OLD) or not any(f" {x} " in s for x in W): continue
        if w[-1] in D and (w[-1] in EX or w[0] not in F): continue
        c[t]+=1; runs.add(f)
print(total,"runs",clicks,"clicks;",sum(c.values()),"newly gated in",len(runs),"runs;",len(c),"names; enter/submitting fills",dict(enter))
for t,n in c.most_common(): print(n,t)
