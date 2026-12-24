# Run: . scripts/env.sh; uv run --no-project --with pillow python evals/offline/valen_pick.py
# Needs the recorded runs in runs/local, which are not in git.
# Offline: given the steps a passed run took, shuffled, does Valen pick the one that came next?
import os,json,glob,random,base64,urllib.request,time,statistics as S,concurrent.futures as F
ROOT=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))); R=ROOT+"/runs/local/final-regression/"; base=os.environ["VALEN_BASE_URL"].rstrip("/"); key=os.environ["VALEN_API_KEY"]
random.seed(4); card=json.load(open(ROOT+"/evals/hillclimb/scorecards/final-regression.json")); seen=set(); J=[]
def desc(a,t):
    k=a["action"]; x=a.get("text") or ""
    return f'type "{x[:60]}" into {t}' if x else f"{k.replace('_',' ')} {t}"
for r in card["results"]:
    if not r["passed"] or r["scenario_id"] in seen: continue
    d=R+r["run_dir"].split("/")[-1]; ev=[json.loads(l) for l in open(d+"/trace.jsonl")]
    st=[(e["tick"],desc(e["action"],e["target"])) for e in ev if e["event"]=="action_exec" and e["action"]["action"]!="wait"]
    goal=next(e["goal"] for e in ev if e["event"]=="run_started")
    if any(e["event"]=="user_update" for e in ev) or len(st)<3: continue
    seen.add(r["scenario_id"])
    for i,(k,x) in enumerate(st):
        f=f"{d}/frames/tick_{k:03}_raw.png"
        if os.path.exists(f): J.append((r["scenario_id"],goal,[y for _,y in st[:i]],x,sorted({y for _,y in st[max(0,i-1):i+4]}),f))
import io
from PIL import Image
def jpg(f):
    b=io.BytesIO(); Image.open(f).convert("RGB").save(b,"JPEG",quality=90); return "data:image/jpeg;base64,"+base64.b64encode(b.getvalue()).decode()
def ask(job):
    sid,goal,done,x,opts,f=job; o=opts[:]; random.shuffle(o); crit={f"o{i}":v for i,v in enumerate(o)}; crit["none"]="None of these can be done on this screen, or the goal is finished."
    q={"next":{"type":"choice","instructions":"Which single action should be done next on this screen to reach the goal? Deal with anything that covers the page first.","criteria":crit}}
    for i,v in enumerate(o): q[f"v{i}"]={"type":"noul","instructions":f"Can this be done right now, without scrolling or opening anything first: {v}?","criteria":{"true":"Its target is visible and nothing covers it.","false":"Its target is not visible, or something covers it."}}
    b={"model":"valen-decision-1-5-9b","state":f"Goal: {goal}\nDone so far:\n"+("\n".join(done) or "Nothing yet."),"images":[{"url":jpg(f)}],"questions":q}
    rq=urllib.request.Request(base+"/systemone",json.dumps(b).encode(),{"Content-Type":"application/json","Authorization":"Bearer "+key}); t=time.time()
    try: a=json.load(urllib.request.urlopen(rq,timeout=12))["answers"]
    except Exception as e: print("  error",type(e).__name__,getattr(e,"code",""),flush=True); return None
    dt=time.time()-t; p=dict(a["next"]["probabilities"]); vis={f"o{i}":a[f"v{i}"].get("probability",a[f"v{i}"].get("noul",0)) for i in range(len(o))}
    pl=max(p,key=p.get); w={k:p[k]*(vis[k] if k in vis else 1) for k in p}; s=sum(w.values()) or 1; fl=max(w,key=w.get)
    tr=next(k for k in crit if crit[k]==x)
    return sid,pl==tr,p[pl],fl==tr,w[fl]/s,vis[tr],dt,len(o),crit[fl],x
random.shuffle(J); J=J[:70]
with F.ThreadPoolExecutor(2) as ex: R_=[r for r in ex.map(ask,J) if r]
print("answered",len(R_),"options",round(S.mean(r[7] for r in R_),1),"guessing",f"{S.mean(1/(r[7]+1) for r in R_):.0%}","median s",round(S.median(r[6] for r in R_),2))
for n,i,j in(("small subgoal",1,2),("small subgoal + must be visible",3,4)):
    print(n,f"right {S.mean(r[i] for r in R_):.0%}")
    for lo in(.5,.7,.8,.9):
        g=[r for r in R_ if r[j]>=lo]
        if g: print(f"   sure at {lo}: keeps {len(g)/len(R_):.0%}, right {S.mean(r[i] for r in g):.0%}")
print("true step judged doable:",f"{S.mean(r[5]>=.5 for r in R_):.0%}")
for r in [r for r in R_ if not r[3]]: print("   wrong:",r[0][:26],"| said:",r[8][:46],"| did:",r[9][:46],f"p={r[4]:.2f}")
