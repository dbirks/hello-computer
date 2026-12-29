# Goal, third round: make the chain of fast decisions as good as it can be, then judge it again

A living plan, like [GOAL.md](GOAL.md) for the second round. Never delete an experiment; mark each kept, not kept or dropped with its numbers. Results go in `DECISIONS.md` from section 116 on.

## The question

The second round said: a chain of saved steps checked by Valen is as reliable as Mistral at every step, but only 10% faster. **Was that the idea, or the way we built and measured it?**

## What a second look at the old runs showed (28 December, before any new run)

1. **Valen is not the slow part.** Its calls are 3 to 4% of the chain's run time, Mistral's still 72 to 78%. A step by Valen takes 0.9 s, of which 0.34 s is Valen. A step by Mistral takes 3.0 to 4.3 s. Only fewer Mistral calls can make the chain faster.
2. **One doubt ended the chain for good** (E57). 1,111 of 1,626 saved steps were thrown away, in 123 of 126 runs at the usual place of the task.
3. **Most doubts were needless.** In 61 of 101 stops Mistral did the refused step at once, on the same screen. (A first version of this page said the recipes had gaps. That was wrong, see section 118.)
4. **"Not sure where" is our limit, not Valen's mistake.** The value says how much attention lies inside the box. For a long row it is small although the place is right. On labelled pages all 26 answers below the limit were right.
5. **No recipe was ever tested before it was used.**
6. **Mistral is quick when its cache is warm:** 0.53 s for a question about a screen, 1.1 s cold (12 screens). In our sets it took 2.3 to 3.6 s, with two or three sides at once and up to 40 pictures.
7. **Qwen4 gets nothing from its cache** (0% for the same prompt four times). It also always ran with hidden thinking.
8. **The 15% limit was our choice.** It was fixed before the run, so it stands for that run, but it is not a law.

## Experiments

Each gets its rule in `DECISIONS.md` before it runs.

| | Idea | Why it could matter | Status |
|---|---|---|---|
| F1 | **Measure without our own load.** `growing` one run at a time, Mistral's call time by number of pictures | Every time so far may be off, for both sides | **done:** our own load added 0.4 to 0.8 s a call. Alone: 1.5 to 1.6 s a call (section 128). Section 117 |
| F2 | **A chain that survives a doubt.** Look a second time after half a second; then Mistral does one step and the chain goes on where it was. Risky steps go to Mistral one at a time. Later: a passed run writes missing steps into the recipe | Most stops were needless | **kept:** 30% less time than `growing`, 44% with F5. Section 128 |
| F3 | **Test the recipe when it is saved.** Valen looks for every target on the recorded screen. If its box misses the recorded click, the name is rewritten until it fits | Most "not sure where" cases should vanish | **dropped, overtaken by F5:** 9 doubts left in 390 actions. Not built. Section 127 |
| F4 | **Better questions for Valen:** short noun phrase instead of a sentence, visible text plus place, a crop around the recorded spot, "is this the same control as before" | Its makers advise short phrases and crops. The confidence is attention inside the box, not a probability | **wording dropped** (118 of 120 hits with each), **limit of 0.60 goes** (all 26 it rejected were right). Crops dropped, overtaken by F5. Sections 117, 127 |
| F5 | **No model at all:** find the recorded picture of the button on the screen in code, ask Valen only when that fails | A few thousandths of a second instead of 0.34 s | **kept:** 20% faster than without, 78 of 78 passed. Section 128 |
| F6 | **Longer chains per look:** one Valen call finds all fields of a form, code fills them all | Removes looks and waits | **dropped on numbers:** only 11 of 506 saved steps (2%) are fields in a row. Section 120 |
| F7 | **Smaller Valen:** 0.8B, 2B and 4B against 9B on the labelled screens, speed and hits | At most 4% of the run time, so only worth it if the chain gets much longer | **dropped:** Valen is 3.3% of the run time. 2B as good as 9B on clean pages (39 against 38 of 40). Section 127 |
| F8 | **Qwen4 again:** thinking off, hits on labelled screens, cache, then whole tasks only if both are good | Earlier tests always had thinking on | **dropped:** 9% faster, 35 against 45 of 50 hits, nothing cached. Section 117 |
| F9 | **Learned tools:** Mistral can call a tested stretch by name, such as "add a song to a playlist", with its own values | Recipes saved nothing on similar tasks. This could work on new ones | **not kept:** the right tool in 14 to 22% of the cases, 70% was asked. Taken out again. Section 131 |
| F10 | **Mistral checks afterwards:** the chain runs on through steps that can be undone, Mistral looks at the result once and before anything that cannot | Published for computer use: 1.27 times faster (arXiv 2612.00870) | **kept,** as part of F2 and F5: Mistral decides only before steps that cannot be undone, and at the end. Section 127 |
| F12 | **Go as soon as the next button is there,** found by its picture, instead of waiting for a calm screen | The wait (0.51 s) is longer than Valen's answer (0.32 s) | **not kept:** 0.21 s a step, 0.3 s was asked. Section 128 |
| F13 | **Say which parts are open:** when the recipe is over, Mistral first writes which parts of the goal are done | After a change of mind the chain forgot open parts, 3 of 9 runs | **kept offline:** stops too early 9 of 24 before, 0 of 24 after. Live, after a change of mind: 118 of 120 passed with the chain, 117 of 120 without. Sections 129, 138 to 142 |
| F14 | **Short search texts:** a recipe adapted to a similar goal may not search with more words than before | Long texts found nothing | **not kept in the end:** too long 28% before, 4% after, but similar tasks gained only 1 to 2%. A recipe now serves its own goal only, so the code is out. Sections 132, 135, 138 to 140 |
| F15 | **A recipe for a new task,** planned by Mistral in one call from the recipes of other tasks | F9 failed at choosing in the middle; adapting whole recipes worked | **not kept:** 69 against 77 of 78 passed, 3% less time. Section 136 |
| F16 | **Fewer needless doubts** by Valen | Each doubt costs a Mistral turn | **not kept,** nothing to change: 9 of 109 were needless, no limit separates them. Section 133 |
| F17 | **Check the row, not only the button:** a strip of the row beside a found button must look as it did when it was recorded, else Valen is asked | In the final test most failed chain runs clicked the right button in the wrong row: the three dots show only on the row under the mouse, so the picture was found "once" | **not kept, offline:** catches 43 of 53 wrong hits but turns away 165 of 450 right ones. Section 139 |
| F18 | **Two votes for a moved button:** a picture found away from its recorded place is clicked only when Valen points there too | All 13 wrong-row clicks in the music runs were 55 or more pixels off | **kept:** no wrong row in the short check, changed pages 21% faster. Section 140 |
| F19 | **The chain's own waits do not use up a step** | Four chain runs had finished everything and failed on the step limit | **kept on the branch,** but it favours the chain: no finished run lost to the limit any more, but four passed runs of set four were one to three steps over the limit of the other side. Section 142 |
| F20 | **Clean the recipe before use:** leave out steps that a later step undid, or keep the shortest of several recordings; no Valen question before a saved key press | In set three, two recipes had recorded a needless right-click and repeated it in all six runs | **dropped, offline:** leaving out detours would save 2 to 4%, the shorter of two recordings −1.0 to +1.1%; 5% was asked. Section 143 |
| F11 | **All kept pieces together** against `growing`, two full sets, with changed names and pages | The verdict | **done, not won.** First version: the rules were met twice, but one checker was wrong; counted right, only once. Repeat with three repairs: **set three fails** (own recipes save 21%, 25% asked), set four holds (−30%, −20%, −44%). Both had to, so **not a win:** the chain stays out of the default build. Sections 137 to 142 |

## Finish line

1. F1 to F8 are decided with numbers. F9 and F10 are decided or have a written reason why not.
2. F11 has run twice on fresh runs, or there is evidence that no piece is worth it.
3. Unseen tasks are not used for tuning. They are scored at most once more, only for a chain that wins F11.
4. At least five failed runs are read before an idea is rejected. A fresh agent recounts the F11 numbers without knowing ours.
5. `STATUS.md` says plainly whether the chain is worth having, for which tasks, and what was wrong in round two. `just check` passes and CI is green on `main`.

"The chain is still not worth it" is a valid result.

### Where it stands (29 December 2026)

1. Met: F1 to F20 are decided, see the table.
2. Met: F11 ran four sets, two per version. Not won.
3. Met: the unseen tasks were not touched. No winner, so no scoring.
4. Met: all failed chain runs were read (section 139 lists 13, sections 141 and 142 three more). Fresh agents recounted all four sets.
5. `STATUS.md` is rewritten. The checks are listed there.

## Rules

The fair-test rules of [GOAL.md](GOAL.md) hold. In addition:

- **Time is judged one run at a time,** both sides in turn. Passes may come from parallel runs.
- **Aim for the full chain on known tasks: at least 25% less time, at most 2 of 114 fewer passes.** Similar tasks are reported separately.
- Offline first: no live run when recorded screens can answer the question.
- pi workers write the code; the orchestrator reviews, runs the checks, commits small and pushes. Plain model names only.
- At least 2 GB of disk stay free. No GPU jobs. Only test pages of our own go to outside services.
- **Stop on 30 December 2026 at 08:00 EST** even if unfinished, with an honest `STATUS.md`.
