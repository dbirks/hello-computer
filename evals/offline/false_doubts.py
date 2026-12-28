"""When Valen turned a saved step down, did Mistral then click the spot Valen had pointed at?

false_doubts.py [SET-PREFIX...]   reads runs/local/*/*/trace.jsonl, no model calls.
A doubt counts as "needless" when the next click or fill that Mistral chose lies inside the box of
the refused look (grown by one hundredth of the screen). Mistral decides without seeing Valen's answer.
"""
import collections, glob, json, re, sys

DOUBT = re.compile(r"^(target_not_visible|low_location_confidence|blocker)")

def events(path):
    for line in open(path):
        try:
            yield json.loads(line)
        except ValueError:
            pass

def point(action):
    if isinstance(action, dict):
        at = action.get("at") or action.get("point")
        if isinstance(at, dict) and "x" in at:
            return at["x"], at["y"]
        for value in action.values():
            found = point(value)
            if found:
                return found
    return None

def main():
    want = sys.argv[1:]
    count = collections.defaultdict(collections.Counter)
    prob = collections.defaultdict(list)
    for path in glob.glob("runs/local/*/*/trace.jsonl"):
        name = path.split("/")[2]
        if "VOID" in name or (want and name.split("-")[0] not in want):
            continue
        run = list(events(path))
        for i, e in enumerate(run):
            if e["event"] != "escalation" or not DOUBT.match(e["reason"]):
                continue
            why = DOUBT.match(e["reason"])[1]
            look = next((x for x in reversed(run[:i]) if x["event"] == "decider_tick"), None)
            act = next((x for x in run[i:] if x["event"] == "action_exec"), None)
            box = look and look["answers"].get("where", {}).get("bbox")
            if not box or not act or "visible" not in look["answers"]:
                count[why]["no box or no action"] += 1
                continue
            at = point(act["action"])
            if not at:
                count[why]["Mistral did something without a place"] += 1
                continue
            inside = box["x1"] - .01 <= at[0] <= box["x2"] + .01 and box["y1"] - .01 <= at[1] <= box["y2"] + .01
            count[why]["needless" if inside else "elsewhere"] += 1
            answers = look["answers"]
            prob[why].append((answers["visible"]["probability"], answers.get("blocker", {}).get("probability", 0),
                              answers["where"]["confidence"], inside))
    for why, c in count.items():
        judged = c["needless"] + c["elsewhere"]
        print(f"{why}: {sum(c.values())} doubts, {judged} with a click after them, needless {c['needless']} ({c['needless']/max(judged,1):.0%}); {dict(c)}")
        column = {"target_not_visible": 0, "blocker": 1, "low_location_confidence": 2}[why]
        for lo, hi in ((0, .05), (.05, .2), (.2, .4), (.4, .6), (.6, .8), (.8, 1.01)):
            part = [p for p in prob[why] if lo <= p[column] < hi]
            if part:
                print(f"    value {lo:.2f} to {hi:.2f}: {len(part)}, needless {sum(p[3] for p in part)/len(part):.0%}")

main()
