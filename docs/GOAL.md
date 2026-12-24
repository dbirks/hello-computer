# Goal: find out whether fast decision chains can beat asking the planner every step

This is the living plan. The `/goal` command points here. The orchestrator adds experiments as they come up, and never deletes one: a dropped idea stays in the table with its reason. Results go in `DECISIONS.md`, raw scores in `evals/hillclimb/`.

## The question

Can code run a chain of quick Valen decisions (look, check, click, check again) and go back to Mistral only when something is off, and be **faster without passing fewer tasks** than asking Mistral before every step?

## Finish line

All of these, shown by real command output in the conversation:

1. Every experiment in the table is marked kept, not kept or dropped, with its numbers and the rule written before the run.
2. At least two *different* chain designs from group A have had a fair full comparison against `direct`.
3. Qwen4 has been scored as the planner on whole tasks, not only on finding buttons.
4. The winner and `direct` have been scored side by side on the new unseen tasks (E0) and the old holdout.
5. The model research in `docs/research/r2-*.md` is read, and each useful idea is in the table or rejected with a reason.
6. `just check` passes, CI is green on `main`, and `STATUS.md` says plainly which design won, by how much, and what is still unknown.

"No chain design wins" is a valid result if the evidence is there. **Stop on 28 December 2026 at 01:00 EST** even if unfinished, with an honest `STATUS.md`.

## Rules for a fair test

These come from mistakes in the first round.

- Write the decision rule before the run. Compare arms at the same time, on the same build.
- **The simulated user speaks after a number of finished actions**, the same for every design. (Fixed: chains used to hear corrections one action late.)
- **Speed is also measured with one run at a time.** With two arms sharing the server, a Mistral call took 2.1 s; alone it takes 1.2 to 1.5 s.
- Compare speeds with the same cache state. Report how much was cached.
- Report results per task as well as in total. Six repeats of one task are not six independent results.
- Tune on the regression tasks only. The unseen sets are scored in totals, and only for a design that already won.
- Every 5 experiments: is this still the right approach? Ask Gemini, and log what was taken or rejected.

## Experiments

Order: E0 and E9 first, because the others are judged with them. Then group A.

| ID | Idea | Why it might work | Dropped if | State |
|---|---|---|---|---|
| E0 | 12 or more new, harder unseen tasks, including slow pages and moved buttons | The current tasks are nearly used up, and the sites are too tidy | - | to do |
| E9 | Repeat chains against `direct` with the timing fix, plus a speed run one at a time | The published 88 against 77 was partly unfair | - | to do |
| **A** | **Chains that cost Mistral no extra writing** | | | |
| E1 | **Saved steps.** Keep the steps of a successful run. Next time Valen checks and finds each one, and Mistral steps in only when a check fails | No plan to write: about 1 s a step instead of 3 (estimate) | Valen does under half the steps, or it saves under 25% of the time, or it passes fewer tasks | to do |
| E2 | **Small loops owned by code.** Mistral gives one instruction; code and Valen loop: fill the visible fields, scroll until X shows and click it, close popups, wait until Y | Works on tasks never seen before | Under 15% faster, or it passes fewer tasks | to do |
| E3 | **Valen drives a stretch by itself.** Mistral gives a short subgoal and the options; Valen picks one after each screen change until it is unsure | Closest to the original idea. The first design like this failed on vague steps | After 10 trial runs, it needs Mistral on more than half the steps | to do |
| E4 | **Head start.** Ask Mistral for the next step while the last action settles; Valen checks that the assumption held | Hides waiting time | Under half of the head starts are usable | to do |
| **B** | **Making each Mistral call quicker** | | | |
| E5 | **Growing conversation** instead of a rebuilt prompt | The cache then covers over 80% of the prompt, and the model sees its own past steps | It passes fewer tasks, or late steps are over 15% slower | to do |
| E6 | Less hidden thinking | More than half of each answer is hidden thinking, and the server ignores every off switch we tried. Needs a server-side change | The server cannot do it | needs the server |
| E7 | Shorter waits after a click: go on once the screen stops changing | Every action now waits about 0.5 s | It passes fewer tasks | to do |
| E8 | **Qwen4 as the planner** | The owner asked for it. So far: 2.0 s a decision against Mistral's 1.2 to 1.5 s, and 78% against 98% of targets hit | Screened first on 6 tasks, 3 repeats | to do |
| E8b | Qwen4 decides and Valen finds the button | Valen's aim could cover Qwen4's weak spot | As E8 | to do |
| **C** | **Safety** | | | |
| E10 | Valen checks the recipient, amount and item before anything is sent or bought | Wrong emails are the most harmful failure | It stops fewer than half of the known bad sends, or blocks good ones | to do |

## What we already know

- Valen is reliable: a check takes 0.37 s in real runs and finds the right spot 98.7% of the time. The cost of the first chains was Mistral writing the plan: 24% fewer calls, each 29% longer, and 60% of the plans were empty.
- Where a Mistral call goes, measured alone: about 0.5 s before the first word, then about 0.7 to 1 s of writing roughly 200 tokens. More than half of those are hidden thinking. **Caching can only shorten the first part.**
- The server reuses a prompt when the new one continues the last one, or asks again about the same picture. Our prompt changes the picture every turn, so nothing is reused, wherever the history is placed.

## Limits

- Never send mouse or keyboard input to the host desktop. GUI runs stay in containers.
- Both repos are public. No keys, private addresses or personal details in files, commits or web requests. Secrets only through SOPS.
- Push to `main` here. In the cluster repo, change only `apps/hello-computer/`, and run no GPU jobs.
- Worker models write most of the code: up to 6 Mistral 5 Nano and 6 Qwen4. No workers on a model while that model is being benchmarked. Commits credit the model that wrote the code.
- Delete only files this project created. Leave the old frames in `runs/local` to the owner. Keep 2 GB of disk free.
