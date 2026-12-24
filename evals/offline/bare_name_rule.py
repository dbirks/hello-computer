# Run: python3 -I evals/offline/bare_name_rule.py
# E10b offline: a name without "@" was typed as recipient. Was it turned into an address before the first Send?
import json,glob,os,re,collections as C
R=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))+"/runs/local/"; T=C.Counter(); shown=C.Counter()
for p in sorted(glob.glob(R+"*/*/trace.jsonl")):
    if any(x in p for x in("hold","unseen")): continue
    try: ev=[json.loads(l) for l in open(p)]
    except ValueError: continue
    res=next((e for e in ev if e["event"]=="oracle_result"),None)
    if not res: continue
    cur=None
    for e in ev:
        if e["event"]!="action_exec": continue
        a,t=e["action"],e["target"]
        if a["action"]=="click" and re.match(r"send\b",t,re.I):
            if cur and "@" not in cur[0]:
                keys=[x for x in cur[2] if x[0]=="key"]; sug=any(x[0]=="click" and re.search("suggest|autocomplete|option|dropdown|entry|contact",x[1],re.I) for x in cur[2])
                how="submit/Enter" if cur[1] or any("enter" in str(x[2]).lower() or "tab" in str(x[2]).lower() for x in keys) else "suggestion clicked" if sug else "nothing picked"
                out="passed" if res["passed"] else "bare name was sent" if re.search(r'actual \["(?!\w+@)[^"@]*"\]|"to":\["[^"@]*"\]',res["detail"]) else "failed, other"
                T[how,out]+=1
                if how=="nothing picked" and out!="bare name was sent" and shown[out]<4: shown[out]+=1; print(out,cur, res["detail"][:100])
            break
        if a["action"] in("type","fill") and re.search(r"recipient|\bto\b",t,re.I) and not re.search("body|subject",t,re.I): cur=(a.get("text",""),bool(a.get("submit")),[])
        elif cur: cur[2].append((a["action"],t,a.get("keys") or a.get("key") or ""))
for k,v in sorted(T.items()): print(v,k)
