# Goal: find out whether fast decision chains can beat asking the planner every step

This is the living plan. The `/goal` command points here. The orchestrator adds experiments as they come up, and never deletes one: a dropped idea stays in the table with its reason. Results go in `DECISIONS.md`, raw scores in `evals/hillclimb/`.

## The question

Can code run a chain of quick Valen decisions (look, check, click, check again) and go back to Mistral only when something is off, and be **faster without passing fewer tasks** than asking Mistral before every step?

## Finish line

All of these, shown by real command output in the conversation:

1. At least 12 experiments have been scored, on live runs or offline. Every experiment in the table is marked kept, not kept or dropped, with its numbers and the rule written before the run. Ideas added after 27 December may stay "not started".
2. At least two *different* chain designs from group A have had a fair full comparison against `direct`.
3. Qwen4 has been scored as the planner on whole tasks, not only on finding buttons.
4. The winner and `direct` have been scored side by side on the new unseen tasks (E0) and the old holdout.
5. The model research in `docs/research/r2-*.md` is read, and each useful idea is in the table or rejected with a reason.
6. Every item under "Double-checking" is done, and its result is in `DECISIONS.md`.
7. `just check` passes, CI is green on `main`, and `STATUS.md` says plainly which design won, by how much, and what is still unknown.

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

## Double-checking

The first round published three wrong conclusions. These checks are there to catch the next ones.

- **A result counts only if it holds twice.** Anything kept is run again as a second fresh set. The overall winner gets a third set, hours later, on a freshly built image.
- **Before an idea is rejected, read at least 5 of its failed runs.** Say whether the idea failed or our build of it did. A bug means fix it and run again.
- **Someone else does the sums.** For the winner and for each group A design, a fresh agent recomputes passes and times from the raw run files, without being told our numbers. Differences are explained.
- **Try to break the winner.** Popups, slow pages, moved buttons, corrections in the middle of a run, and a saved recipe that does not fit.
- **Go back over the first round.** List each conclusion in `DECISIONS.md` sections 1 to 20 that rests on a shared server, one set, or the old correction timing. Repeat those that could change the outcome.
- **Small samples are named as such.** Every published number says how many runs it comes from.

## Experiments

Order: E0 and E9 first, because the others are judged with them. Then group A.

| ID | Idea | Why it might work | Dropped if | State |
|---|---|---|---|---|
| E0 | 12 or more new, harder unseen tasks, including slow pages and moved buttons | The current tasks are nearly used up, and the sites are too tidy | - | built: 14 tasks, all solved by scripted input. Not scored yet, not read by the orchestrator |
| E9 | Repeat chains against `direct` with the timing fix, plus a speed run one at a time | The published 88 against 77 was partly unfair | - | **done, the first conclusion stands**, 24 December: `split` 62 of 72 against 66, 6.5% shorter (10% was asked). DECISIONS.md, section 67. One at a time: `growing` 49% longer than `direct`, replay 18% shorter, `split` 26% longer (section 69) |
| **A** | **Chains that cost Mistral no extra writing** | | | |
| E1 | **Saved steps.** Keep the steps of a successful run. Next time Valen checks and finds each one, and Mistral steps in only when a check fails | No plan to write: about 1 s a step instead of 3 (estimate). A related system reports 3.2x lower latency ([ActionEngine](https://arxiv.org/abs/2602.20502)) | Valen does under half the steps, or it saves under 25% of the time, or it passes fewer tasks | **not kept as it is**, 24 December: 68 of 72 passed, the same as `direct`; Valen decided 55 and 59% of the steps; 21% shorter on the same tasks, 5% on siblings, 25% was needed. Goes on as E19 and E20. DECISIONS.md, section 29 |
| E2 | **Small loops owned by code.** Mistral gives one instruction; code and Valen loop: fill the visible fields, scroll until X shows and click it, close popups, wait until Y | Works on tasks never seen before | Under 15% faster, or it passes fewer tasks | **not kept as it is**, 24 December: 64 of 72 passed against 68 for `direct`, 2 fewer were allowed. A loop ran in only 8 of 72 runs; the 6 checkout runs among them were 20% shorter. Goes on as E22. DECISIONS.md, section 32 |
| E3 | **Valen drives a stretch by itself.** Once per task Mistral writes short subgoals, each with a visible end and the exact texts to type. Valen picks the next action from a short list of what is on the screen, until it says done or is unsure | Closest to the original idea, and published: [ScopeAct](https://arxiv.org/abs/2609.30186) reports 1.7 to 4.8x faster runs and slightly more passes. Offline, see below | After 10 trial runs, it needs Mistral on more than half the steps | **dropped** by its own rule, 24 December: in 24 trial runs Mistral still decided 53, 50 and 73% of the steps. It passed 22 of 24 and was slower in all three rounds (+61%, +37%, +23%). Details in DECISIONS.md, section 26 |
| E3b | Read the list of buttons from the accessibility tree instead of asking Mistral for it | In ScopeAct, passes fell from 96% to 58% without its list builder. We do not read the tree yet | Over 10% of visible controls are missing from the tree | **dropped**, 24 December: it was a repair for E3 (Valen drives), and E3 itself was dropped |
| E4 | **Head start.** Ask Mistral for the next step while the last action settles; Valen checks that the assumption held | Hides waiting time | Under half of the head starts are usable | **not kept**, 24 December: 66 of 72 against 69, 0.8% shorter; 82% of the early answers were used. DECISIONS.md, section 56 |
| E19 | **Cheaper start for replay:** no fitting call when the goal is the same; otherwise Mistral lists only what changes, and steps that have nothing to do with the old goal already run meanwhile | Fitting took 15% of replay's time on the siblings (65 of 435 s, 24 runs) | Under 10% shorter than replay today, or it passes more than 1 of 24 fewer | **not kept**, 24 December: 0.2% shorter than plain replay on the siblings, the rule asked for 10%. 24 runs a side. DECISIONS.md, section 37 |
| E20 | **Valen says when it is done:** after the last saved step Valen checks the result, and Mistral is not asked | The last call took another 12% (54 of 435 s). Without both calls replay could be at most 31% faster than `direct`, instead of 5% | Offline: it calls more than 2% of unfinished screens done | **dropped** offline, 24 December: at a safe limit it recognises 52 and 46% of the finished screens (969 answers), half was needed. DECISIONS.md, section 33 |
| E21 | **Look again just before clicking:** take one more picture; when the spot under the pointer has changed since the decision, do not click but decide again | 1 to 2 s pass between the picture and the click. In the newsletter task a news bar slid in meanwhile, the page moved down, and the click opened an article (3 of 130 recorded newsletter runs, all three in the sibling version). It can happen to every design | Accidental clicks do not go down, or it costs more than 3% time | **kept, to be confirmed**, 24 December: 67 of 72 on both sides, 3.7% shorter, no accident in 96 runs. DECISIONS.md, section 47 |
| E21b | **Second look, tested where the danger is real:** eight known tasks where a bar slides in 1.1 s after the page and pushes everything down (Gemini: "no accident in 96 runs proves little") | In the ordinary tasks something moves before a click in only about 1 run of 5 | With the second look, at least a third fewer clicks on the wrong thing, no fewer passes, and on the ordinary tasks at most 3% longer | **kept**, 24 December: 1 wrong click against 14, 48 of 48 against 42 with late bars, +0.2% time on ordinary tasks. All of the difference comes from one task. DECISIONS.md, section 60 |
| E22 | **Small loops for forms, with the rule against bare names** (E2 + E10b) | Checkout was 20% faster with a loop (6 runs against 6), and 4 of the 8 failed runs were mails to a bare name | On tasks with forms it passes fewer than `direct` with E10b, or is under 15% shorter | **not kept**, 24 December: on tasks with a form 23 of 27 against 26, 6.6% shorter (15% was asked). DECISIONS.md, section 67 |
| E23 | **Fewer handovers in replay:** trust Valen's spot when it clearly sees the target, and let it look three saved steps ahead | After a handover Mistral chose a step of the recipe anyway 87 times in 72 runs, 14% of the time | It passes more than 2 of 72 fewer, or is under 5% shorter | **not kept**, 24 December: 13.7% shorter, but 3 fewer passes of 72 and only a sixth fewer handovers. DECISIONS.md, section 37 |
| E24 | **Several visible steps in one answer:** Mistral adds up to three more steps on things it can already see; code checks that the spot is unchanged and goes on without any model | 22% of all follow-up steps were on something already visible (258 of 1147). No recipe is needed | It passes more than 2 of 72 fewer, or is under 8% shorter | **not kept**, 24 December: 68 of 72 against 69, 1.4% slower. It saved 64 calls, but every answer got 29% longer. DECISIONS.md, section 40 |
| E25 | **Announced end:** with the last step Mistral says what will prove success, and Valen checks that one thing | The last call costs about 12% of a run. Narrower than E20 | As E24, or more than 1 of 72 runs ends too early | **not kept**, 24 December: 64 of 72 against 69, 2.1% slower; 4 of 25 announced ends recognised. DECISIONS.md, section 40 |
| E26 | **Growing conversation for reliability**, on the hardest known tasks and the long ones | It passed 5 more of 72 than `direct` and never went in circles, seen after the fact | It passes fewer than 6 more of 66, or is more than 10% slower | **kept and confirmed**, 24 December: 57 of 66 against 43, then 60 against 47 and 14% shorter. On ordinary tasks no lead. DECISIONS.md, sections 45, 52 and 65 |
| E27 | **Replay with E19 and E23 together, once more on new runs** | It passed 66 of 72 against 65 and was 24.8% (siblings) and 31.3% (regression) shorter, just short of the mark | It misses any part of the rule again; then replay is closed | **not kept as the default**, 24 December: 91 of 96 against 85 of 94, 28.5% shorter on regression but 17.1% on the siblings, 25% was asked. Stays as an option. Replay is closed. DECISIONS.md, section 43 |
| E13 | **Two chains together:** saved steps when there is a recipe, Valen driving when there is not | Each covers what the other cannot | It is no better than the better one alone | only makes sense with E3, which is dropped. Next idea in its place: saved steps, and small loops when there is no recipe (E1 + E2) |
| E28 | Much shorter answers from Mistral (idea from Gemini) | About 99 of 189 tokens of an answer are visible text | - | **dropped before building**, 24 December: tried twice in round one (experiments 10 and 10b), fewer passes and no gain in real runs. DECISIONS.md, section 41 |
| E29 | Scroll on without Mistral until Valen sees the target (idea from Gemini) | Saves the calls between two scrolls | They are under 5% of all actions | **dropped**, 24 December: 127 of 3,810 actions, 3%. DECISIONS.md, section 41 |
| E30 | **Typing at the cursor or over a selection**, without a click first | In a real editor our typing wiped a whole note in 2 of 3 runs, although Mistral had selected the right line | Text is still destroyed, or it passes more than 2 of 72 fewer | first half met, 24 December: desktop 47 of 48 against 46 (`direct` 43), no note wiped out against 1 (`direct` 4). In the first set 46 against 48, both misses faults of ours. The ordinary tasks run again with E34b. DECISIONS.md, sections 54 and 66 |
| E33 | **One more look before "done":** when the goal has several parts or the user has changed it, code asks Mistral once to go through the parts before the run ends | With `growing`, 14 of 22 failed runs ended with a wrong "done"; circles have nearly gone (2 of 138 runs) | On regression, corrections and long tasks it does not at least halve the wrong "done" endings, or runs get more than 5% longer | **not kept**, 24 December: wrong "done" fell from 8 to 3 of 114, but the check changed only 1 run of 72 and that one failed. DECISIONS.md, section 65 |
| E34 | **A longer memory:** the growing conversation keeps up to 40 pictures instead of 8 before it starts afresh | A call with 13,000 tokens is as quick as one with 4,000, because 88% comes from the cache. The limit of 8 is our own, and 106 of 118 restarts in long tasks come from it | On the hard and long tasks it passes fewer than 4 more of 66 than with 8 pictures, or is over 5% longer | **missed, runs again as E34b**, 24 December: 64 of 66 against 60, but 13.8% longer, partly through a fault of ours. DECISIONS.md, section 65 |
| E34b | **Longer memory again, with 20 and with 40 pictures,** and every picture encoded only once | We encoded every picture afresh for every call, up to 1.1 s a call. The server is as quick with 20 pictures as with 8 | Under 4 more passes of 66 than with 8 pictures, or over 5% longer | repair built and proven (section 66), queued. Rule in DECISIONS.md, section 65 |
| E39 | **All kept pieces together,** beside plain `growing` and `direct` | They were tested one by one. Together they may get in each other's way | Fewer passes than plain `growing`, or over 5% longer. Then the last piece added comes out | not started, waits for the queued ones. Rule in DECISIONS.md, section 68 |
| E40 | **Drop old pictures, keep all the text** of the growing conversation, at most 4 pictures | At times the server takes 5 to 19 s for a call with 20 to 40 pictures, although all is in its cache. And today a fresh start throws away the answers too | More than 2 of 114 fewer passes than with 8 pictures, or neither shorter nor better on hard tasks | built, tried out and queued. Rule in DECISIONS.md, section 69 |
| E35 | **Replay beside the growing conversation,** also with recipes that do not quite fit (moved buttons, panels, slow pages) | Replay has only ever been compared with `direct`. The new base is better | It passes more than 2 of 72 fewer than `growing`, or is under 15% shorter | queued. Rule in DECISIONS.md, section 57 |
| E36 | **A new chain: Qwen4 decides, Valen finds the button, the conversation grows** | Valen's aim gave Qwen4 12 more passes of 72, and a Qwen4 call takes half as long as one to Mistral at the moment | Beside `growing` with Mistral it passes more than 2 of 72 fewer, or is under 10% shorter, also with one run at a time | built and queued. Rule in DECISIONS.md, section 58 |
| E38 | **Qwen4 drives, Valen aims, Mistral takes the decisive turns:** a corrected goal, an action without effect, a repeated step, anything risky, and "done" | The original idea with a driver that knows the goal. In 72 recorded runs 72% of the turns would stay with Qwen4, and all 5 failures passed through a turn that goes to Mistral | Beside `growing` with Mistral it passes more than 2 of 72 fewer, or is under 15% shorter, also with one run at a time | built, repaired after a trial run (section 64) and queued. Rule in DECISIONS.md, section 62 |
| E10c | **Valen looks when Enter is pressed after a bare name:** is a suggestion with an address on the screen? If not, the name stays open and the mail is not sent yet | 9 of 18 mails to a bare name came after an Enter, which E10b takes for "address picked" | Offline: on pictures of the mail app Valen is wrong in more than 1 of 20 | offline passed, 24 December: 0 of 60 wrong. Built and queued. Rule in DECISIONS.md, section 60 |
| E31 | **A recorded recipe as a hint:** the growing conversation gets the steps of an earlier run as text, and Mistral still decides every step ([Agent Workflow Memory](https://arxiv.org/abs/2409.07429) reports 25% and 51% more solved tasks on two web tests) | Fewer searching steps, without any handover between models. Uses the recipes we already have | Beside `growing` it passes more than 2 of 72 fewer, or is under 10% shorter | **not kept**, 24 December: 70 of 72 against 72, 4.4% shorter (10% was asked). DECISIONS.md, section 56 |
| E32 | **Small pieces instead of whole recipes** (from the second Gemini review): code knows short stretches of 2 to 5 steps from other tasks in the same program, for example "open the menu, then Add to playlist". When one fits, Valen checks it and code runs it | Replay needs a recipe of nearly the same task. Pieces could help on new tasks too | Offline, no model: in passed runs, under 25% of the steps follow the step before them in the same way as in some other task of that program, with every typed text found in the goal | **dropped**, 24 December: enough steps repeat (48%), but Valen picks the right piece in only 46% of the cases where it is at least 90% sure. DECISIONS.md, section 49 |
| E14 | Mistral names 3 possible next steps, Valen picks one once the screen has changed | A published version is 6.1x faster than others ([V-Droid](https://arxiv.org/abs/2503.15937)), but its picker was trained for the job. Gemini calls it a waste | Offline: the right step is among the 3 less than 90% of the time | **dropped**, 24 December, on the numbers of E24 (longer answers) and E32 (Valen right in 57%). DECISIONS.md, section 49 |
| **B** | **Making each Mistral call quicker** | | | |
| E5 | **Growing conversation** instead of a rebuilt prompt | The cache then covers over 80% of the prompt, and the model sees its own past steps | It passes fewer tasks, or late steps are over 15% slower | **not kept for speed**, 24 December: +2% time with 74% of the prompt from the cache. It passed 69 of 72 against 64, so it goes on as E26. DECISIONS.md, section 36 |
| E6 | Less hidden thinking | More than half of each answer is hidden thinking, and the server ignores every off switch we tried. Needs a server-side change | The server cannot do it | **dropped for this round:** the server ignores every off switch we tried, and only its owner can change that. Noted in STATUS.md |
| E7 | Shorter waits after a click: go on once the screen stops changing | Every action now waits about 0.5 s | It passes fewer tasks | **not kept**, 24 December: first test 6.8% shorter, second only 1.4% (4% was asked). Waits 0.13 s less per action, that is about 3% of a run. No task suffered. DECISIONS.md, sections 42 and 52 |
| E18 | Act before Mistral has finished writing: the progress note comes last and is not needed for the action | The action is known earlier | Under 10% of a call | **dropped** offline, 24 December: the note is a fifth of the visible text, about 0.1 s of a 2.1 s call (999 answers). A call is about 0.9 s fixed, 0.7 s of hidden thinking and 0.4 s of visible text |
| E8 | **Qwen4 as the planner** | The owner asked for it. So far: 2.0 s a decision against Mistral's 1.2 to 1.5 s, and 78% against 98% of targets hit | Screened first on 6 tasks, 3 repeats | **not kept**, 24 December: 60 of 72 against 67, 7.6% shorter. One action in ten did nothing. DECISIONS.md, section 47 |
| E8b | Qwen4 decides and Valen finds the button | Valen's aim could cover Qwen4's weak spot | As E8 | **kept as an option**, 24 December: 67 of 72 against 55 for Qwen4 alone, 8.3% instead of 15.4% of actions without effect. DECISIONS.md, section 58 |
| E8c | **Ask Qwen4 for positions in another way.** Its failed runs show positions with x in pixels and y on our 0 to 1000 scale, on a button it had found exactly. Offline: the same recorded screens with today's wording, with clearer wording, and with plain pixels | E8 was rejected partly for a mix-up that our wording invites. A fault of ours has to be fixed and run again | Offline, on the same screens: no wording gives at least 5 points more hits than today's. If one does, E8 is run again with it, with the rule of section 40 | **not kept**, 24 December: on 170 fresh screens 69% hits with pixels against 66%. E8 stays rejected. DECISIONS.md, section 48 |
| E37 | **No click before typing:** one sentence tells Mistral that typing clicks the field by itself | 60 of 1,531 calls were such a first click, 4.3% of Mistral's time. The instructions never said it is not needed | The first clicks do not halve, it passes more than 2 of 72 fewer, or more typed text gets lost | built and queued. Rule in DECISIONS.md, section 61 |
| E15 | Smaller or cropped screenshots | Fewer picture tokens before the first word | It hits fewer than 97% of targets, or saves under 0.1 s a call | queued, offline. 150 recorded screens in full size (twice), three quarters and half. Goes on with at least 97% of the hits of the second full-size round and calls at least 0.1 s shorter |
| **C** | **Safety** | | | |
| E11 | Compare the screen before and after each action, and ask Valen whether it did what was meant | Published step checkers add 5 to 7 points | On recorded runs its answer does not separate steps that worked from steps that did not | **dropped**, 24 December: 0.58 on 90 recorded steps, where 0.50 is guessing ([script](../evals/offline/valen_step_check.py)). It caught 11% of repeated steps. Looking at the misses, most of those steps did work; the plan was going in circles |
| E12 | Notice a circle in code: same screen, same action as before. Then do not allow that action again, instead of adding a note | Going in circles is the most common failure. Two attempts with a note failed, because the model reads it and repeats anyway | It passes no more of the four tasks where circles were seen | first half met, 24 December: 30 of 48 against 24 on the tasks with circles. The other tasks are queued. DECISIONS.md, section 58 |
| E10 | Valen checks the recipient, amount and item before anything is sent or bought | Wrong emails are the most harmful failure | It stops fewer than half of the known bad sends, or blocks good ones | **dropped** for emails, 24 December: on 6 bad and 45 good sends, a limit of 0.95 stops 1 of 6 and blocks no good one; a limit of 0.99 stops 5 of 6 but blocks 18% of the good ones ([script](../evals/offline/valen_send_check.py)). Few bad sends, and the limits were picked on the same runs. Orders were not tested |
| E10b | A plain rule in code: a bare name was typed as recipient, and neither Enter nor a suggestion followed. Then do not send yet | Offline this was the case in 15 sends, and all 15 went to a bare name and failed. 186 passed runs typed a name and did pick a suggestion or press Enter | It blocks a send that was right | **not kept**, 24 December: right all 3 times it stepped in, but 2 mails still went to a bare name, after a separate Enter. 42 of 45 against 43. DECISIONS.md, section 59 |
| **D** | **Does it work anywhere else?** | | | |
| E16 | Real desktop apps in the container, such as a text editor and a file manager, instead of our own web pages | Every score so far comes from four web pages we wrote ourselves | - (this is a check, not a change) | done, 24 December: Mistral 20 of 24, Qwen4 13 of 24. Found a fault that destroys documents, see E30. DECISIONS.md, section 44 |
| E17 | Long tasks of 30 to 60 steps | Every task so far ends within about 30 steps. Chains and the growing conversation should show their strengths and faults here | - (a check) | scored with E26: `direct` 12 of 24, `growing` 19 of 24. DECISIONS.md, section 45 |

## What we already know

- Valen is reliable: a check takes 0.37 s in real runs and finds the right spot 98.7% of the time. The cost of the first chains was Mistral writing the plan: 24% fewer calls, each 29% longer, and 60% of the plans were empty.
- Where a Mistral call goes, measured alone: about 0.5 s before the first word, then about 0.7 to 1 s of writing roughly 200 tokens. More than half of those are hidden thinking. **Caching can only shorten the first part.**
- The server reuses a prompt when the new one continues the last one, or asks again about the same picture. Our prompt changes the picture every turn, so nothing is reused, wherever the history is placed.

- **Can Valen choose the next step?** Tested offline on 70 recorded steps ([script](../evals/offline/valen_pick.py)). "Right" means the same step as the recorded run, so some of the misses may also have worked.

  | What Valen was offered | Right | When at least 70% sure |
  |---|---:|---:|
  | About 10 steps from the whole task | 60% | 74%, on 54% of steps |
  | About 4 steps around the current one | 73% | 91%, on 61% of steps |
  | The same 4, counting only what can be done on this screen | **79%** | **92%, on 69% of steps** |

  So Valen can drive short stretches, but not a whole task. The lists came from runs that worked, so this is a best case.

## Ideas from the papers we are not trying

| Idea | Why not |
|---|---|
| Undoing guesses on a copy of the desktop (Eidolon) | Needs a way to copy a running desktop in milliseconds |
| Training a small model or a router | No training data to speak of, and no GPU jobs allowed |
| Numbers drawn on the screenshot | Reported to hurt small models; plain text options do better |
| Drafting model for faster writing on the server | Needs a change on the model server. Worth asking for together with E6 |
| A second model that judges each step from the picture before and after | Checkers accept 65% of plausible but wrong clicks in the published test. Our own two tries point the same way: Valen recognised 46% of finished screens (E20) and 4 of 25 announced ends (E25). Code already notices when nothing changed |
| Predicting trouble from the course of many old runs (state machines learned from traces) | Helps to stop early, not to be faster or pass more. Circles are caught by a plain rule (E12) |
| State machines or behaviour trees written by hand for each program | Needs work for every program; the agent is meant for any program. In our real-program check (E16) it had never seen either one |
| Finding a saved plan by key words of the goal | Only needed when recipes are used by default. Replay missed its mark (E27), so there is nothing to look up yet |
| A library of small programs the agent writes for itself, or a crawler that maps each program first | High effort, needs writing and testing code for each program. Too big for this round |
| Shorter history or cut-out pictures instead of whole ones | The published gain disappears at the same budget. Our growing conversation gains from the full pictures, and the cache makes them free (E26) |

## Limits

- Never send mouse or keyboard input to the host desktop. GUI runs stay in containers.
- Both repos are public. No keys, private addresses or personal details in files, commits or web requests. Secrets only through SOPS.
- Push to `main` here. In the cluster repo, change only `apps/hello-computer/`, and run no GPU jobs.
- Worker models write most of the code: up to 6 Mistral 5 Nano and 6 Qwen4. No workers on a model while that model is being benchmarked. Commits credit the model that wrote the code.
- Delete only files this project created. Leave the old frames in `runs/local` to the owner. Keep 2 GB of disk free.
